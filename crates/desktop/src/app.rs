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
    windows::{Shortcut, Windows},
    workbench::Workbench,
};

#[derive(Debug)]
enum Message {
    Activation(activation::Message),
    Backend(backend::Message),
    Workbench(workbench::Message),
    Window(windows::Message),
}

struct Desktop {
    userdata: PathBuf,
    activation_errors: mpsc::Sender<io::Error>,
    backend: Backend,
    workbench: Workbench,
    settings: Settings,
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
        workbench.restore(&settings);
        let mut desktop = Desktop {
            settings,
            userdata,
            activation_errors: activation_errors.clone(),
            backend: Backend::default(),
            workbench,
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
        .settings(iced::Settings {
            default_text_size: iced::Pixels(style::TEXT_SIZE as f32),
            ..Default::default()
        })
        .title(Desktop::title)
        .theme(Desktop::theme)
        .subscription(|desktop: &Desktop| {
            iced::Subscription::batch([
                Windows::subscription(desktop.workbench.usage_open()).map(Message::Window),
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
    fn title(&self, _: window::Id) -> String {
        match self.workbench.current_path() {
            Some(path) => format!("ice code - {}", path.display()),
            None => "ice code".to_owned(),
        }
    }

    fn theme(&self, _: window::Id) -> Theme {
        self.settings
            .preferences
            .appearance
            .environment_theme(&self.backend.workspace.themes)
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
                Task::batch([open, self.windows.focus_main().map(Message::Window)])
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
                    .update(message, &self.backend, &mut self.settings)
                {
                    workbench::Action::Task(task) => task.map(Message::Workbench),
                    workbench::Action::Settings(action) => self.update_settings(action),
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
            Message::Window(message) => self.update_window(message),
        }
    }

    fn update_settings(&mut self, action: settings::Action) -> Task<Message> {
        match action {
            settings::Action::None => Task::none(),
            settings::Action::RefreshProviders => {
                self.backend.refresh_providers().map(Message::Backend)
            }
            settings::Action::ReviewGuides(enabled) => {
                if let Some(session) = &self.backend.session
                    && let Err(error) = session.set_review_guides_enabled(enabled)
                {
                    self.settings.set_error(error.to_string());
                }
                Task::none()
            }
            settings::Action::RenameProject { id, title, request } => {
                let session = self.backend.session.clone();
                Task::perform(
                    backend::blocking(move || {
                        let session = session
                            .ok_or_else(|| io::Error::other("The local service is unavailable"))?;
                        session.rename_project(&id, &title)?;
                        Ok(title)
                    }),
                    move |result| {
                        Message::Workbench(workbench::Message::Settings(
                            settings::Message::ProjectNameSaved { request, result },
                        ))
                    },
                )
            }
        }
    }

    fn update_window(&mut self, message: windows::Message) -> Task<Message> {
        match self.windows.update(message) {
            windows::Action::Task(task) => task.map(Message::Window),
            windows::Action::Shortcut(shortcut) if self.settings.is_open() => {
                if matches!(shortcut, Shortcut::Escape) {
                    let _ = self.settings.update(settings::Message::Close);
                }
                Task::none()
            }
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
        if !self.windows.is_main(id) {
            return Space::new().into();
        }
        tab_order(
            self.workbench
                .view(
                    &self.backend,
                    &self.settings,
                    self.windows.main_size,
                    self.windows.main_maximized,
                )
                .map(Message::Workbench),
        )
        .into()
    }
}
