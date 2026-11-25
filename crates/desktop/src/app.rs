use std::{error::Error, io, path::PathBuf, sync::mpsc};

use iced::{Element, Task, Theme, widget::Space, window};
use shadcn_iced::{ApplicationExt, primitive::tab_order};
use t3coder_core::runtime::RuntimePaths;

use crate::activation;

mod backend;
mod brand;
mod settings;
mod style;
mod titlebar;
mod usage;
mod windows;
mod workbench;

use self::{
    backend::Backend,
    settings::Settings,
    usage::Usage,
    windows::{Kind, Windows},
    workbench::Workbench,
};

#[derive(Debug)]
enum Message {
    Activation(activation::Message),
    Backend(backend::Message),
    Workbench(workbench::Message),
    Settings(settings::Message),
    Usage(usage::Message),
    Window(windows::Message),
}

struct Desktop {
    userdata: PathBuf,
    activation_errors: mpsc::Sender<io::Error>,
    backend: Backend,
    workbench: Workbench,
    settings: Settings,
    usage: Usage,
    windows: Windows,
    closing: bool,
}

pub(crate) fn run(paths: RuntimePaths, workspace: Option<PathBuf>) -> Result<(), Box<dyn Error>> {
    let (activation_errors, errors) = mpsc::channel();
    println!(
        "ice code desktop userdata {}",
        paths.userdata_dir().display()
    );
    let boot = move || {
        let userdata = paths.userdata_dir();
        let (windows, main_window) = Windows::open_main();
        let settings = Settings::load(&userdata);
        let mut workbench = Workbench::default();
        workbench.restore_right_panel(settings.right_panel_tabs());
        let mut desktop = Desktop {
            settings,
            userdata,
            activation_errors: activation_errors.clone(),
            backend: Backend::default(),
            workbench,
            usage: Usage::default(),
            windows,
            closing: false,
        };
        let activation = match activation::listen(&paths) {
            Ok(task) => task.map(Message::Activation),
            Err(error) => {
                return (
                    desktop,
                    Task::done(Message::Activation(activation::Message::Failed(error))),
                );
            }
        };
        let open = workspace
            .clone()
            .map_or_else(Task::none, |path| {
                desktop.workbench.open(path, &desktop.backend)
            })
            .map(Message::Workbench);
        let connect = desktop
            .backend
            .connect(desktop.userdata.clone())
            .map(Message::Backend);
        (
            desktop,
            Task::batch([main_window.map(Message::Window), activation, connect, open]),
        )
    };
    iced::daemon(boot, Desktop::update, Desktop::view)
        .title(Desktop::title)
        .theme(Desktop::theme)
        .subscription(|desktop: &Desktop| {
            iced::Subscription::batch([
                Windows::subscription().map(Message::Window),
                desktop
                    .workbench
                    .subscription(&desktop.backend, desktop.settings.preferences.show_details)
                    .map(Message::Workbench),
            ])
        })
        .shadcn_iced()
        .run()?;
    if let Ok(error) = errors.try_recv() {
        return Err(error.into());
    }
    Ok(())
}

impl Desktop {
    fn title(&self, id: window::Id) -> String {
        match self.windows.kind(id) {
            Some(Kind::Settings) => "ice code — Settings".to_owned(),
            Some(Kind::Usage) => "ice code — Usage".to_owned(),
            _ => match self.workbench.current_path() {
                Some(path) => format!("ice code - {}", path.display()),
                None => "ice code".to_owned(),
            },
        }
    }

    fn theme(&self, _: window::Id) -> Theme {
        self.settings.preferences.appearance.theme()
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        if self.closing {
            return Task::none();
        }
        match message {
            Message::Activation(activation::Message::Open(command)) => {
                if command.completed.is_closed() {
                    return Task::none();
                }
                let open = self
                    .workbench
                    .open(command.path, &self.backend)
                    .map(Message::Workbench);
                let _ = command.completed.send(());
                Task::batch([
                    open,
                    self.windows.show(Kind::Workbench).map(Message::Window),
                ])
            }
            Message::Activation(activation::Message::Failed(error)) => {
                let _ = self.activation_errors.send(error);
                self.shutdown().chain(iced::exit())
            }
            Message::Backend(message) => match self.backend.update(message) {
                backend::Action::None => Task::none(),
                backend::Action::Connected(events) => Task::batch([
                    events.map(Message::Backend),
                    self.workbench
                        .connect(&self.backend)
                        .map(Message::Workbench),
                ]),
                backend::Action::WorkspaceChanged => {
                    self.workbench.sync(&self.backend).map(Message::Workbench)
                }
            },
            Message::Workbench(message) => {
                match self
                    .workbench
                    .update(message, &self.backend, &self.settings)
                {
                    workbench::Action::Task(task) => task.map(Message::Workbench),
                    workbench::Action::Settings => {
                        self.windows.show(Kind::Settings).map(Message::Window)
                    }
                    workbench::Action::Usage => self.windows.show(Kind::Usage).map(Message::Window),
                    workbench::Action::Titlebar(message) => {
                        self.update_window(windows::Message::Titlebar(message))
                    }
                    workbench::Action::ToggleFavorite(model) => {
                        if let Err(error) = self.settings.toggle_favorite(model) {
                            self.workbench
                                .show_composer_error(format!("Could not save favorites: {error}"));
                        }
                        Task::none()
                    }
                    workbench::Action::Retry => self
                        .backend
                        .connect(self.userdata.clone())
                        .map(Message::Backend),
                }
            }
            Message::Settings(message) => {
                let before = self.settings.preferences.show_details;
                let action = self.settings.update(message);
                if before != self.settings.preferences.show_details {
                    self.workbench.use_details_preference();
                }
                match action {
                    settings::Action::None => Task::none(),
                    settings::Action::RefreshProviders => {
                        self.backend.refresh_providers().map(Message::Backend)
                    }
                    settings::Action::Close => {
                        self.windows.close(Kind::Settings).map(Message::Window)
                    }
                }
            }
            Message::Usage(message) => {
                if self.usage.update(message) {
                    return self.windows.close(Kind::Usage).map(Message::Window);
                }
                Task::none()
            }
            Message::Window(message) => self.update_window(message),
        }
    }

    fn update_window(&mut self, message: windows::Message) -> Task<Message> {
        match self.windows.update(message) {
            windows::Action::Task(task) => task.map(Message::Window),
            windows::Action::Shortcut(shortcut) => self
                .workbench
                .shortcut(shortcut, &self.backend)
                .map_or_else(Task::none, |message| {
                    Task::done(Message::Workbench(message))
                }),
            windows::Action::Quit => self.shutdown().chain(iced::exit()),
        }
    }

    fn shutdown(&mut self) -> Task<Message> {
        self.closing = true;
        if self.backend.session.is_some() {
            let tabs = self.workbench.saved_right_panel(&self.backend.workspace);
            if let Err(error) = self.settings.save_right_panel_tabs(tabs) {
                eprintln!("ice code: could not save right panel tabs: {error}");
            }
        }
        self.backend.shutdown().map(Message::Backend)
    }

    fn view(&self, id: window::Id) -> Element<'_, Message> {
        let preferences = self.settings.preferences;
        let colors = preferences.appearance.colors();
        let content = match self.windows.kind(id) {
            Some(Kind::Workbench) => self
                .workbench
                .view(
                    &self.backend,
                    &self.settings,
                    self.windows.main_size.width,
                    self.windows.main_maximized,
                )
                .map(Message::Workbench),
            Some(Kind::Settings) => self
                .settings
                .view(self.backend.providers.as_ref(), colors)
                .map(Message::Settings),
            Some(Kind::Usage) => self
                .usage
                .view(&self.backend.workspace, colors)
                .map(Message::Usage),
            None => Space::new().into(),
        };
        tab_order(content).into()
    }
}
