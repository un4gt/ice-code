use std::{error::Error, io, path::PathBuf, sync::mpsc};

use ice::{config::ConfigFile, runtime::RuntimePaths};
use iced::{
    Element, Task, Theme,
    widget::{Space, button, column, container, text},
    window,
};
use shadcn_iced::{ApplicationExt, primitive::tab_order};

use crate::activation;

#[cfg(windows)]
mod accessibility;
mod backend;
mod brand;
mod i18n;
mod notifications;
mod scrolling;
mod settings;
mod style;
mod syntax;
pub(crate) use syntax::check_grammars;

#[cfg(target_os = "windows")]
pub(crate) fn cleanup_cli_on_uninstall() {
    if let Ok(paths) = RuntimePaths::resolve(None) {
        settings::cleanup_cli_on_uninstall(&paths.userdata_dir());
    }
}
mod titlebar;
mod updater;
mod updates;
mod usage;
mod windows;
mod workbench;

use self::{backend::Backend, settings::Settings, windows::Windows, workbench::Workbench};

#[derive(Debug)]
enum Message {
    Update(updates::Event),
    #[cfg(windows)]
    WorkspaceActivated(activation::OpenWorkspace, io::Result<String>),
    Notification(notifications::Event),
    Activation(activation::Message),
    #[cfg(windows)]
    Accessibility(accessibility::Event),
    Backend(backend::Message),
    Workbench(workbench::Message),
    Remote(u64, workbench::remote::Event),
    Window(windows::Message),
    SystemTheme(iced::theme::Mode),
}

struct Desktop {
    #[cfg(windows)]
    pending_activation: Option<activation::OpenWorkspace>,
    notifications: notifications::Notifications,
    userdata: PathBuf,
    activation_errors: mpsc::Sender<io::Error>,
    backend: Backend,
    workbench: Workbench,
    remote: workbench::remote::Workspace,
    settings: Settings,
    theme: style::AppTheme,
    remote_theme: style::AppTheme,
    windows: Windows,
    closing: bool,
    #[cfg(windows)]
    accessibility: accessibility::Bridge,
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
        #[cfg(windows)]
        let (accessibility, listen) = accessibility::Bridge::new();
        let mut settings = Settings::load(&userdata, config.clone());
        let (windows, main_window) = Windows::open_main(
            settings.saved_window(),
            #[cfg(windows)]
            accessibility.sender.clone(),
        );
        let mut workbench = Workbench::default();
        workbench.restore(&settings);
        if let Some(error) = settings.take_error() {
            workbench.show_settings_error(error);
        }
        if let Some(error) = settings.desktop_updates.error() {
            workbench.show_settings_error(error.to_owned());
        }
        let check_updates = settings.desktop_updates.startup().map(Message::Update);
        let refresh_cli = settings
            .refresh_cli_command()
            .map(|message| Message::Workbench(workbench::Message::Settings(message)));
        let backend = Backend::default();
        let remote = workbench::remote::Workspace::default();
        let theme = style::AppTheme::new(
            settings.preferences.appearance,
            &backend.workspace.themes,
            settings.system_theme,
        );
        let remote_theme = style::AppTheme::new(
            settings.preferences.appearance,
            &remote.backend.workspace.themes,
            settings.system_theme,
        );
        let mut desktop = Desktop {
            #[cfg(windows)]
            pending_activation: None,
            notifications: Default::default(),
            settings,
            theme,
            remote_theme,
            userdata,
            activation_errors: activation_errors.clone(),
            backend,
            workbench,
            remote,
            windows,
            closing: false,
            #[cfg(windows)]
            accessibility,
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
                check_updates,
                refresh_cli,
                activation,
                #[cfg(windows)]
                listen.map(Message::Accessibility),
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
                desktop
                    .settings
                    .desktop_updates
                    .subscription()
                    .map(Message::Update),
                #[cfg(windows)]
                desktop
                    .accessibility
                    .subscription()
                    .map(Message::Accessibility),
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
    fn finish_activation(&mut self, command: activation::OpenWorkspace) -> Task<Message> {
        if command.completed.is_closed() {
            return Task::none();
        }
        let open = self
            .workbench
            .open(command.path, &self.backend)
            .map(Message::Workbench);
        let _ = command.completed.send(Ok(()));
        Task::batch([open, self.windows.focus_main().map(Message::Window)])
    }

    fn title(&self, _: window::Id) -> String {
        if self.settings.remote_selected()
            && let Some((_, _, snapshot)) = self.settings.paired_workspace()
        {
            return format!("ice code - {}", snapshot.label);
        }
        match self.workbench.current_path() {
            Some(path) => format!("ice code - {}", path.display()),
            None => "ice code".to_owned(),
        }
    }

    fn theme(&self, _: window::Id) -> Theme {
        if self.showing_remote_workspace() {
            self.remote_theme.theme()
        } else {
            self.theme.theme()
        }
    }

    fn showing_remote_workspace(&self) -> bool {
        self.settings.remote_selected()
            && !self.settings.is_open()
            && self.settings.paired_workspace().is_some()
    }

    fn sync_themes(&mut self) {
        self.theme.sync(
            self.settings.preferences.appearance,
            &self.backend.workspace.themes,
            self.settings.system_theme,
        );
        self.remote_theme.sync(
            self.settings.preferences.appearance,
            &self.remote.backend.workspace.themes,
            self.settings.system_theme,
        );
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        #[cfg(windows)]
        let refresh = self.accessibility.active
            && !matches!(&message, Message::Accessibility(_))
            && !self.closing;
        let mode = self.settings.preferences.notification_mode;
        let task = self.dispatch(message);
        self.sync_themes();
        if mode != self.settings.preferences.notification_mode {
            self.notifications.clear();
        }
        #[cfg(windows)]
        if refresh && !self.closing {
            return Task::batch([
                task,
                Task::done(Message::Accessibility(accessibility::Event::Poll)),
            ]);
        }
        task
    }

    fn dispatch(&mut self, message: Message) -> Task<Message> {
        if self.closing {
            return Task::none();
        }
        match message {
            Message::Update(event) => {
                let updates = &mut self.settings.desktop_updates;
                if matches!(event, updates::Event::InstallerStarted(Ok(()))) && updates.installing()
                {
                    return self.shutdown().chain(iced::exit());
                }
                let previous_error = updates.error().map(str::to_owned);
                let task = updates.update(event);
                if let Some(error) = updates.error()
                    && Some(error) != previous_error.as_deref()
                {
                    self.workbench.show_settings_error(error.to_owned());
                }
                task.map(Message::Update)
            }
            Message::Notification(event) => self.notification_event(event),
            #[cfg(windows)]
            Message::Accessibility(event) => {
                let remote = self.settings.remote_selected()
                    && !self.settings.is_open()
                    && self.settings.paired_workspace().is_some();
                let (workbench, backend) = if remote {
                    (&self.remote.workbench, &self.remote.backend)
                } else {
                    (&self.workbench, &self.backend)
                };
                let remote_generation = remote.then_some(self.remote.generation);
                self.accessibility
                    .update(event, self.windows.main, workbench, backend)
                    .map(move |event| match event {
                        accessibility::Output::Bridge(e) => Message::Accessibility(e),
                        accessibility::Output::Workbench(m) => {
                            if let Some(generation) = remote_generation {
                                Message::Remote(generation, workbench::remote::Event::Workbench(m))
                            } else {
                                Message::Workbench(m)
                            }
                        }
                    })
            }
            Message::SystemTheme(mode) => {
                self.settings.system_theme = mode;
                Task::none()
            }
            #[cfg(windows)]
            Message::Activation(activation::Message::Open(command)) => {
                if command.completed.is_closed() {
                    return Task::none();
                }
                let Some(session) = self.backend.session.clone() else {
                    if let Some(error) = &self.backend.error {
                        let _ = command.completed.send(Err(io::Error::other(error.clone())));
                    } else {
                        self.pending_activation = Some(command);
                    }
                    return Task::none();
                };
                let path = command.path.clone();
                Task::future(async move {
                    let result = tokio::task::spawn_blocking(move || {
                        session.open_project(&path, &path).map(|project| project.id)
                    })
                    .await
                    .map_err(io::Error::other)
                    .and_then(|r| r);
                    Message::WorkspaceActivated(command, result)
                })
            }
            #[cfg(windows)]
            Message::WorkspaceActivated(mut command, result) => {
                if command.completed.is_closed() {
                    return Task::none();
                }
                let result = result.and_then(|project| {
                    let session = self
                        .backend
                        .session
                        .as_ref()
                        .ok_or_else(|| io::Error::other("Workspace session closed"))?;
                    session.set_project_mcp_environment(
                        &project,
                        std::mem::take(&mut command.environment),
                    )
                });
                if let Err(error) = result {
                    let _ = command.completed.send(Err(error));
                    return Task::none();
                }
                self.finish_activation(command)
            }
            #[cfg(not(windows))]
            Message::Activation(activation::Message::Open(command)) => {
                self.finish_activation(command)
            }
            Message::Activation(activation::Message::Failed(error)) => {
                let _ = self.activation_errors.send(error);
                self.shutdown().chain(iced::exit())
            }
            Message::Backend(message) => match self.backend.update(message) {
                backend::Action::None => {
                    #[cfg(windows)]
                    if let Some(error) = &self.backend.error
                        && let Some(command) = self.pending_activation.take()
                    {
                        let _ = command.completed.send(Err(io::Error::other(error.clone())));
                    }
                    Task::none()
                }
                backend::Action::Connected(events) => {
                    let notices = self.notifications.local(
                        &self.backend.workspace,
                        self.settings.preferences.notification_mode,
                    );
                    if let Some(error) = self
                        .backend
                        .session
                        .as_ref()
                        .and_then(|session| session.configuration_error())
                    {
                        self.workbench.show_settings_error(error.to_owned());
                    }
                    #[cfg(windows)]
                    let pending_activation = self.pending_activation.take();
                    #[cfg(windows)]
                    let has_pending_activation = pending_activation.is_some();
                    #[cfg(not(windows))]
                    let has_pending_activation = false;
                    let sync = if has_pending_activation {
                        Task::none()
                    } else {
                        self.workbench.sync(&self.backend).map(Message::Workbench)
                    };
                    Task::batch([
                        #[cfg(windows)]
                        pending_activation.map_or_else(Task::none, |open| {
                            Task::done(Message::Activation(activation::Message::Open(open)))
                        }),
                        #[cfg(windows)]
                        self.settings
                            .start_wsl()
                            .map(|m| Message::Workbench(workbench::Message::Settings(m))),
                        notices.map(Message::Notification),
                        events.map(Message::Backend),
                        sync,
                        self.workbench
                            .connect(&self.backend)
                            .map(Message::Workbench),
                    ])
                }
                backend::Action::WorkspaceChanged(completed) => {
                    if self.settings.preferences.in_app_notifications {
                        self.workbench.notify_completed_turns(&completed);
                    }
                    Task::batch([
                        self.notifications
                            .local(
                                &self.backend.workspace,
                                self.settings.preferences.notification_mode,
                            )
                            .map(Message::Notification),
                        self.workbench.sync(&self.backend).map(Message::Workbench),
                    ])
                }
            },
            Message::Remote(generation, event) => {
                if self.settings.paired_workspace().map(|(id, _, _)| id) != Some(generation) {
                    return Task::none();
                }
                let task = match event {
                    workbench::remote::Event::Thread(id, result) => self.remote.detail(id, result),
                    workbench::remote::Event::Workbench(message) => {
                        let result = self.remote.update(message, &mut self.settings);
                        let task = match result {
                            workbench::Action::Task(task) => {
                                task.map(workbench::remote::Event::Workbench)
                            }
                            workbench::Action::Settings(action) => {
                                return self.update_settings(action);
                            }
                            workbench::Action::Titlebar(message) => {
                                return self.update_window(windows::Message::Titlebar(message));
                            }
                            workbench::Action::ToggleFavorite(model) => {
                                if let Some((_, remote, snapshot)) =
                                    self.settings.paired_workspace()
                                {
                                    let device = &self.settings.favorite_models;
                                    let favorite = !snapshot
                                        .preferences
                                        .favorites
                                        .as_deref()
                                        .unwrap_or(device)
                                        .contains(&model);
                                    let patch = ice::provider::ModelPreferencesPatch::favorite(
                                        &model, favorite, device,
                                    );
                                    let remote = remote.clone();
                                    return Task::perform(
                                        async move {
                                            remote
                                                .call(
                                                    "server.updateSettings",
                                                    serde_json::json!({"patch":patch}),
                                                )
                                                .await
                                                .map_err(|e| e.to_string())
                                        },
                                        |result| {
                                            Message::Workbench(workbench::Message::Settings(
                                                settings::Message::OperationFinished(result),
                                            ))
                                        },
                                    );
                                }
                                Task::none()
                            }
                            workbench::Action::Retry => Task::none(),
                        };
                        Task::batch([task, self.remote.subscribe()])
                    }
                };
                task.map(move |event| Message::Remote(generation, event))
            }
            Message::Workbench(message) => {
                let remote_changed = matches!(
                    message,
                    workbench::Message::Settings(settings::Message::Provider(
                        settings::providers::Message::RemoteSnapshot(..)
                            | settings::providers::Message::Disconnect
                            | settings::providers::Message::Paired(_)
                    ))
                );
                let task = match self.workbench.update_with_colors(
                    message,
                    &self.backend,
                    &mut self.settings,
                    self.theme.appearance(),
                    self.theme.colors(),
                ) {
                    workbench::Action::Task(task) => task.map(Message::Workbench),
                    workbench::Action::Settings(action) => self.update_settings(action),
                    workbench::Action::Titlebar(message) => {
                        self.update_window(windows::Message::Titlebar(message))
                    }
                    workbench::Action::ToggleFavorite(model) => {
                        let device = &self.settings.favorite_models;
                        let favorites = self
                            .backend
                            .workspace
                            .environment_preferences
                            .favorites
                            .as_deref()
                            .unwrap_or(device);
                        let patch = ice::provider::ModelPreferencesPatch::favorite(
                            &model,
                            !favorites.contains(&model),
                            device,
                        );
                        self.update_settings(settings::Action::ConfigureProvider(
                            settings::providers::Change::Preferences(patch),
                            None,
                        ))
                    }
                    workbench::Action::Retry => self
                        .backend
                        .connect(self.userdata.clone())
                        .map(Message::Backend),
                };
                if remote_changed {
                    if let Some((generation, remote, snapshot)) = self.settings.paired_workspace() {
                        self.notifications.forget_remote(Some(generation));
                        let notices = snapshot.notification_threads.as_ref().map_or_else(
                            Task::none,
                            |threads| {
                                self.notifications.observe(
                                    Some(generation),
                                    threads.clone(),
                                    self.settings.preferences.notification_mode,
                                )
                            },
                        );
                        return Task::batch([
                            self.notifications
                                .review_guides(
                                    Some(generation),
                                    &snapshot.workspace.pull_request_guides,
                                    self.settings.preferences.notification_mode,
                                )
                                .map(Message::Notification),
                            notices.map(Message::Notification),
                            task,
                            self.remote
                                .snapshot(generation, remote, snapshot)
                                .map(move |e| Message::Remote(generation, e)),
                        ]);
                    }
                    self.remote = Default::default();
                    self.notifications.forget_remote(None);
                }
                task
            }
            Message::Window(message) => self.update_window(message),
        }
    }

    fn update_settings(&mut self, action: settings::Action) -> Task<Message> {
        if let Some(error) = self.settings.take_error() {
            self.workbench.show_settings_error(error);
        }
        match action {
            settings::Action::Sharing(message) => self
                .settings
                .sharing
                .update(message, &mut self.backend)
                .map(|m| Message::Workbench(workbench::Message::Settings(m))),
            settings::Action::DesktopUpdate(command) => self
                .settings
                .desktop_updates
                .command(command)
                .map(Message::Update),
            settings::Action::UpdateChannel(channel) => self
                .settings
                .desktop_updates
                .change_channel(channel)
                .map(Message::Update),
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
                    self.workbench.show_settings_error(
                        i18n::current()
                            .could_not_open_path(&path.display().to_string(), &error.to_string()),
                    );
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
                let unavailable = i18n::updates().local_service_unavailable;
                Task::perform(
                    backend::blocking(move || {
                        let session = session.ok_or_else(|| io::Error::other(unavailable))?;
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
                let unavailable = i18n::updates().local_service_unavailable;
                Task::perform(
                    backend::blocking(move || {
                        let session = session.ok_or_else(|| io::Error::other(unavailable))?;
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
            settings::Action::LanguageChanged(id) => self
                .workbench
                .language_changed(id, self.backend.session.as_ref())
                .map(Message::Workbench),
            settings::Action::Antigravity(request) => {
                Task::perform(request.execute(self.backend.session.clone()), |result| {
                    Message::Workbench(workbench::Message::Settings(settings::Message::Provider(
                        settings::providers::Message::Antigravity(result),
                    )))
                })
            }
            settings::Action::ConfigureProvider(change, ticket) => {
                let session = self.backend.session.clone();
                let unavailable = i18n::updates().local_service_unavailable;
                Task::perform(
                    async move {
                        let session = session.ok_or_else(|| unavailable.to_owned())?;
                        change
                            .apply(&session)
                            .await
                            .map_err(|error| error.to_string())
                    },
                    move |result| {
                        Message::Workbench(workbench::Message::Settings(
                            settings::Message::Provider(settings::providers::Message::Saved(
                                ticket, result,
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
                let unavailable = i18n::updates().local_service_unavailable;
                Task::perform(
                    backend::blocking(move || {
                        let session = session.ok_or_else(|| io::Error::other(unavailable))?;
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
        operate: impl FnOnce(ice_code_server::local::Session) -> io::Result<()> + Send + 'static,
    ) -> Task<Message> {
        let session = self.backend.session.clone();
        let unavailable = i18n::updates().local_service_unavailable;
        Task::perform(
            backend::blocking(move || {
                let session = session.ok_or_else(|| io::Error::other(unavailable))?;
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
        if self.settings.desktop_updates.confirming()
            && let windows::Message::KeyPress(id, press) = &message
            && self.windows.is_main(*id)
        {
            if press.key == iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape) {
                return Task::done(Message::Update(updates::Event::Confirmed(false)));
            }
            return Task::none();
        }
        if let windows::Message::Focus(id, focused) = &message
            && self.windows.is_main(*id)
        {
            self.notifications.focused = *focused;
            if *focused {
                self.notifications.clear()
            }
        }
        if let windows::Message::KeyPress(id, press) = &message
            && self.windows.is_main(*id)
            && self.settings.is_open()
        {
            let action = self.settings.key_press(press);
            return self.update_settings(action);
        }
        let active = if self.settings.remote_selected() {
            &self.remote.workbench
        } else {
            &self.workbench
        };
        if active.gallery_open()
            && let windows::Message::KeyPress(id, press) = &message
            && self.windows.is_main(*id)
        {
            use iced::keyboard::{Key, key::Named};
            use workbench::gallery::Event;
            let event = match press.key {
                Key::Named(Named::Escape) if !press.repeat => Event::Close,
                Key::Named(Named::ArrowLeft) if press.modifiers.is_empty() => Event::Step(false),
                Key::Named(Named::ArrowRight) if press.modifiers.is_empty() => Event::Step(true),
                _ => return Task::none(),
            };
            let message = workbench::Message::Gallery(event);
            return if self.settings.remote_selected() {
                Task::done(Message::Remote(
                    self.remote.generation,
                    workbench::remote::Event::Workbench(message),
                ))
            } else {
                Task::done(Message::Workbench(message))
            };
        }
        match self.windows.update(
            message,
            &self.settings.keybindings,
            windows::ShortcutContext {
                usage_open: active.usage_open(),
                find_bar_open: active.find_bar_open(),
                palette_open: active.palette_open(),
            },
        ) {
            windows::Action::Task(task) => task.map(Message::Window),
            windows::Action::Shortcut(shortcut)
                if self.settings.remote_selected()
                    && !self.settings.is_open()
                    && self.settings.paired_workspace().is_some() =>
            {
                let generation = self.remote.generation;
                self.remote
                    .workbench
                    .shortcut(shortcut, &self.remote.backend, &self.settings)
                    .map_or_else(Task::none, |m| {
                        Task::done(Message::Remote(
                            generation,
                            workbench::remote::Event::Workbench(m),
                        ))
                    })
            }
            windows::Action::Shortcut(_)
                if self.settings.remote_selected() && !self.settings.is_open() =>
            {
                Task::none()
            }
            windows::Action::Shortcut(shortcut) => self
                .workbench
                .shortcut(shortcut, &self.backend, &self.settings)
                .map_or_else(Task::none, |message| {
                    Task::done(Message::Workbench(message))
                }),
            windows::Action::Modifiers(modifiers) => {
                self.workbench.set_modifiers(modifiers);
                self.remote.workbench.set_modifiers(modifiers);
                Task::none()
            }
            windows::Action::Quit if self.settings.desktop_updates.installing() => Task::none(),
            windows::Action::Quit => self.shutdown().chain(iced::exit()),
        }
    }

    fn shutdown(&mut self) -> Task<Message> {
        self.closing = true;
        self.notifications.clear();
        if let Err(error) = self.settings.save_window(self.windows.saved_state()) {
            eprintln!("ice code: could not save window bounds: {error}");
        }
        if self.backend.session.is_some() {
            let tabs = self.workbench.saved_right_panel(&self.backend.workspace);
            if let Err(error) = self.settings.save_right_panel_tabs(tabs) {
                eprintln!("ice code: could not save right panel tabs: {error}");
            }
        }
        self.backend.shutdown().map(Message::Backend)
    }

    fn notification_event(&mut self, event: notifications::Event) -> Task<Message> {
        use notifications::{Event, Target};
        match event {
            Event::GuideLoaded(g, key, result) => {
                if self.settings.paired_workspace().map(|(n, _, _)| n) == Some(g) {
                    match result {
                        Ok(record) => self.notifications.guide = Some((key, record)),
                        Err(error) => self.workbench.show_settings_error(error),
                    }
                }
                Task::none()
            }
            Event::CloseGuide => {
                self.notifications.guide = None;
                Task::none()
            }
            Event::Release(key, token, title) => self
                .notifications
                .release(
                    key,
                    token,
                    title,
                    self.settings.preferences.notification_mode,
                )
                .map(Message::Notification),
            Event::Finished(key, id, result) => {
                self.notifications.finished(&key, id);
                match result {
                    Err(e) => {
                        self.workbench
                            .show_settings_error(i18n::current().system_notification_error(&e));
                        return Task::none();
                    }
                    Ok(false) => return Task::none(),
                    Ok(true) => {}
                }
                let open = match key {
                    Target::Guide(Some(g), key) => {
                        let Some((current, remote, _)) = self.settings.paired_workspace() else {
                            return Task::none();
                        };
                        if g != current {
                            return Task::none();
                        }
                        let Some((host, pr)) = key.split_once('/') else {
                            return Task::none();
                        };
                        let Some((repo, number)) = pr
                            .rsplit_once('#')
                            .and_then(|(repo, n)| Some((repo, n.parse::<u64>().ok()?)))
                        else {
                            return Task::none();
                        };
                        let payload =
                            serde_json::json!({"repository":repo,"host":host,"number":number});
                        let remote = remote.clone();
                        Task::perform(
                            async move {
                                let record = remote
                                    .request("pullRequests.reviewGuide", payload)
                                    .await
                                    .map_err(|e| e.to_string())?;
                                serde_json::from_value(record).map_err(|e| e.to_string())
                            },
                            move |result| Message::Notification(Event::GuideLoaded(g, key, result)),
                        )
                    }
                    Target::Guide(None, key) => {
                        self.notifications.guide = self
                            .backend
                            .workspace
                            .pull_request_guides
                            .get(&key)
                            .cloned()
                            .map(|record| (key, record));
                        Task::none()
                    }
                    Target::Thread(env, id) => {
                        if let Some(g) = env
                            && self.settings.paired_workspace().map(|(n, _, _)| n) != Some(g)
                        {
                            return Task::none();
                        }
                        self.settings.update(settings::Message::Close);
                        if self.settings.remote_selected() != env.is_some() {
                            self.settings.update(settings::Message::Provider(
                                settings::providers::Message::Remote(env.is_some()),
                            ));
                        }
                        if let Some(g) = env {
                            let open = self
                                .remote
                                .workbench
                                .open_thread_from_settings(id, &self.remote.backend)
                                .map(workbench::remote::Event::Workbench);
                            Task::batch([open, self.remote.subscribe()])
                                .map(move |e| Message::Remote(g, e))
                        } else {
                            self.workbench
                                .open_thread_from_settings(id, &self.backend)
                                .map(Message::Workbench)
                        }
                    }
                };
                Task::batch([self.windows.focus_main().map(Message::Window), open])
            }
        }
    }
    fn view(&self, id: window::Id) -> Element<'_, Message> {
        self.settings.preferences.typography.apply_ui();
        let base = self.workspace_view(id);
        if let Some(dialog) = self
            .settings
            .desktop_updates
            .confirmation(&self.backend.workspace)
        {
            return iced::widget::stack![
                base,
                dialog.map(|confirmed| Message::Update(updates::Event::Confirmed(confirmed)))
            ]
            .into();
        }
        let Some((key, record)) = self.notifications.guide.as_ref() else {
            return base;
        };
        let mut content = column![].spacing(10);
        let t = i18n::updates();
        if let Some(run) = record.run.as_ref().filter(|r| r["_tag"] == "Failed") {
            content = content.push(text(run["detail"].as_str().unwrap_or(t.notif_guide_failed)));
        } else if let Some(stops) = record.guide.as_ref().and_then(|g| g["stops"].as_array()) {
            for stop in stops {
                content = content
                    .push(
                        text(stop["title"].as_str().unwrap_or_default())
                            .font(shadcn_iced::font::semibold()),
                    )
                    .push(text(stop["summary"].as_str().unwrap_or_default()));
            }
        }
        let modal: Element<'_, notifications::Event> =
            shadcn_iced::dialog::dialog(Space::new().width(iced::Fill).height(iced::Fill), true)
                .title(t.review_guide_title)
                .description(key.clone())
                .width(640.0)
                .content(iced::widget::scrollable(content).height(iced::Length::Shrink))
                .on_close(notifications::Event::CloseGuide)
                .into();
        iced::widget::stack![base, modal.map(Message::Notification)].into()
    }

    fn workspace_view(&self, id: window::Id) -> Element<'_, Message> {
        if !self.windows.is_main(id) {
            return Space::new().into();
        }
        if self.settings.remote_selected()
            && !self.settings.is_open()
            && let Some((generation, _, _)) = self.settings.paired_workspace()
        {
            return tab_order(
                self.remote
                    .workbench
                    .view_with_colors(
                        &self.remote.backend,
                        &self.settings,
                        self.remote_theme.appearance(),
                        self.remote_theme.colors(),
                        self.windows.main_size,
                        self.windows.main_maximized,
                    )
                    .map(move |m| {
                        Message::Remote(generation, workbench::remote::Event::Workbench(m))
                    }),
            )
            .into();
        }
        if self.settings.remote_selected() && !self.settings.is_open() {
            let t = i18n::updates();
            let view: Element<'_, workbench::Message> = container(
                column![
                    text(t.remote_workspace_unavailable),
                    button(t.environment_settings).on_press(workbench::Message::Sidebar(
                        workbench::sidebar::Message::Settings
                    )),
                ]
                .spacing(12),
            )
            .center(iced::Fill)
            .into();
            return view.map(Message::Workbench);
        }
        tab_order(
            self.workbench
                .view_with_colors(
                    &self.backend,
                    &self.settings,
                    self.theme.appearance(),
                    self.theme.colors(),
                    self.windows.main_size,
                    self.windows.main_maximized,
                )
                .map(Message::Workbench),
        )
        .into()
    }
}
