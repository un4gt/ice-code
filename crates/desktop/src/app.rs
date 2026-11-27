use std::{error::Error, io, path::PathBuf, sync::mpsc};

use iced::{Element, Task, Theme, widget::Space, window};
use shadcn_iced::{ApplicationExt, primitive::tab_order};
use t3coder_core::{config::ConfigFile, runtime::RuntimePaths};

use crate::activation;

mod backend;
mod brand;
mod scrolling;
mod settings;
mod style;
mod titlebar;
mod usage;
mod windows;
mod workbench;

use self::{backend::Backend, settings::Settings, windows::Windows, workbench::Workbench};

#[derive(Debug)]
enum Message {
    Activation(activation::Message),
    Backend(backend::Message),
    Workbench(workbench::Message),
    Window(windows::Message),
    SystemTheme(iced::theme::Mode),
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
    let config = ConfigFile::user()?;
    println!(
        "ice code desktop userdata {}",
        paths.userdata_dir().display()
    );
    let boot = move || {
        let userdata = paths.userdata_dir();
        let (windows, main_window) = Windows::open_main();
        let mut settings = Settings::load(&userdata, config.clone());
        let mut workbench = Workbench::default();
        workbench.restore(&settings);
        if let Some(error) = settings.take_error() {
            workbench.show_settings_error(error);
        }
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
            Task::batch([
                main_window.map(Message::Window),
                activation,
                connect,
                open,
                iced::system::theme().map(Message::SystemTheme),
            ]),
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
                Windows::subscription().map(Message::Window),
                iced::system::theme_changes().map(Message::SystemTheme),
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
            .environment_theme(&self.backend.workspace.themes, self.settings.system_theme)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        if self.closing {
            return Task::none();
        }
        match message {
            Message::SystemTheme(mode) => {
                self.settings.system_theme = mode;
                Task::none()
            }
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
                backend::Action::Connected(events) => {
                    if let Some(error) = self
                        .backend
                        .session
                        .as_ref()
                        .and_then(|session| session.configuration_error())
                    {
                        self.workbench.show_settings_error(error.to_owned());
                    }
                    Task::batch([
                        events.map(Message::Backend),
                        self.workbench
                            .connect(&self.backend)
                            .map(Message::Workbench),
                    ])
                }
                backend::Action::WorkspaceChanged(completed) => {
                    if self.settings.preferences.in_app_notifications {
                        self.workbench.notify_completed_turns(&completed);
                    }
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
                                .show_settings_error(format!("Could not save favorites: {error}"));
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
        if let Some(error) = self.settings.take_error() {
            self.workbench.show_settings_error(error);
        }
        match action {
            settings::Action::None => Task::none(),
            settings::Action::Task(task) => {
                task.map(|message| Message::Workbench(workbench::Message::Settings(message)))
            }
            settings::Action::OpenThread(id) => self
                .workbench
                .open_thread_from_settings(id, &self.backend)
                .map(Message::Workbench),
            settings::Action::OpenPath(path) => {
                if let Err(error) = open::that_detached(&path) {
                    self.workbench
                        .show_settings_error(format!("Could not open {}: {error}", path.display()));
                }
                Task::none()
            }
            settings::Action::MutateThread(id, mutation) => self
                .workbench
                .mutate_thread_from_settings(id, mutation, &self.backend)
                .map(Message::Workbench),
            settings::Action::EnableTask(id, enabled) => self
                .settings_operation(move |session| session.set_scheduled_task_enabled(id, enabled)),
            settings::Action::RunTask(id) => {
                self.settings_operation(move |session| session.run_scheduled_task(id))
            }
            settings::Action::DeleteTask(id) => {
                self.settings_operation(move |session| session.delete_scheduled_task(id))
            }
            settings::Action::SaveTask(id, request, settings) => {
                let session = self.backend.session.clone();
                Task::perform(
                    backend::blocking(move || {
                        let session = session
                            .ok_or_else(|| io::Error::other("The local service is unavailable"))?;
                        session.save_scheduled_task(id, *settings)
                    }),
                    move |result| {
                        Message::Workbench(workbench::Message::Settings(
                            settings::Message::Scheduled(settings::scheduled::Message::Saved(
                                request, result,
                            )),
                        ))
                    },
                )
            }
            settings::Action::Environment(change) => self.settings_operation(move |session| {
                session.set_environment_preferences(|preferences| change.apply(preferences))
            }),
            settings::Action::Theme(change) => self.settings_operation(move |session| {
                session.set_theme_preferences(|preferences| change.apply(preferences))
            }),
            settings::Action::ThreadDefaults(change) => {
                self.settings_operation(move |session| match change {
                    settings::threads::Change::Model(project, model) => {
                        session.set_default_thread_model(project.as_deref(), model)
                    }
                    settings::threads::Change::Workspace(project, mode) => {
                        session.set_default_thread_workspace(project.as_deref(), mode)
                    }
                    settings::threads::Change::Fallback(model) => session
                        .set_environment_preferences(|preferences| {
                            preferences.fallback_thread_model = model
                        }),
                })
            }
            settings::Action::SaveTheme(id, theme) => {
                let session = self.backend.session.clone();
                let theme_id = id.clone();
                Task::perform(
                    backend::blocking(move || {
                        let session = session
                            .ok_or_else(|| io::Error::other("The local service is unavailable"))?;
                        session.set_theme_preferences(|preferences| {
                            settings::appearance::Change::Save(theme_id, theme).apply(preferences)
                        })
                    }),
                    move |result| {
                        Message::Workbench(workbench::Message::Settings(settings::Message::Theme(
                            settings::appearance::Message::Saved(id, result),
                        )))
                    },
                )
            }
            settings::Action::RefreshProviders => {
                self.backend.refresh_providers().map(Message::Backend)
            }
            settings::Action::ConfigureProvider(draft) => {
                let session = self.backend.session.clone();
                Task::perform(
                    async move {
                        let session =
                            session.ok_or_else(|| "The local service is unavailable".to_owned())?;
                        session
                            .configure_provider(
                                draft.id.trim().to_owned(),
                                draft.driver,
                                draft.display_name,
                                draft.command,
                                draft.enabled,
                                draft.create,
                            )
                            .await
                            .map_err(|error| error.to_string())
                    },
                    |result| {
                        Message::Workbench(workbench::Message::Settings(
                            settings::Message::Provider(settings::providers::Message::Saved(
                                result,
                            )),
                        ))
                    },
                )
            }
            settings::Action::ReviewGuides(enabled) => {
                if let Some(session) = &self.backend.session
                    && let Err(error) = session.set_review_guides_enabled(enabled)
                {
                    self.workbench.show_settings_error(error.to_string());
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

    fn settings_operation(
        &self,
        operate: impl FnOnce(t3coder_server::local::Session) -> io::Result<()> + Send + 'static,
    ) -> Task<Message> {
        let session = self.backend.session.clone();
        Task::perform(
            backend::blocking(move || {
                let session =
                    session.ok_or_else(|| io::Error::other("The local service is unavailable"))?;
                operate(session)
            }),
            |result| {
                Message::Workbench(workbench::Message::Settings(
                    settings::Message::OperationFinished(result),
                ))
            },
        )
    }

    fn update_window(&mut self, message: windows::Message) -> Task<Message> {
        if let windows::Message::KeyPress(id, press) = &message
            && self.windows.is_main(*id)
            && self.settings.is_open()
        {
            let action = self.settings.key_press(press);
            return self.update_settings(action);
        }
        match self.windows.update(
            message,
            &self.settings.keybindings,
            self.workbench.usage_open(),
        ) {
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
