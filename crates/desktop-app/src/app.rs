use std::{error::Error, io, path::PathBuf, sync::mpsc};

use ice::{config::ConfigFile, runtime::RuntimePaths};
use iced::{
    Element, Task, Theme,
    widget::{Space, button, column, container, text},
    window,
};
use shadcn_iced::{ApplicationExt, primitive::tab_order};

use ice_desktop_i18n as i18n;
#[cfg(windows)]
use ice_desktop_platform::accessibility;
use ice_desktop_platform::{activation, notifications};
use ice_desktop_settings as settings;
use ice_desktop_transcript::html_render;
use ice_desktop_updater as updates;
use ice_desktop_usage as usage;
use ice_ui::{brand, motion, scrolling, style, titlebar};

mod backend;
mod environments;
mod memory;
mod sessions;
mod windows;
mod workbench;

use self::{backend::Backend, settings::Settings, windows::Windows, workbench::Workbench};

#[cfg(windows)]
pub fn cleanup_cli_on_uninstall() {
    if let Ok(paths) = RuntimePaths::resolve(None) {
        settings::cleanup_cli_on_uninstall(&paths.userdata_dir());
    }
}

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
    Environment(ice_desktop_environments::Event),
    Sessions(sessions::Event),
    Usage(usage::Message),
    Window(windows::Message),
    SystemTheme(iced::theme::Mode),
    Frame(iced::time::Instant),
    HtmlFrame,
    Memory(ice_desktop_platform::memory::Sample),
}

fn update_confirmation(message: String) -> Element<'static, bool> {
    use iced::Fill;
    use shadcn_iced::{button::Size, dialog::dialog};
    use style::ButtonStyle;
    let locale = i18n::current();
    let t = locale.updates();

    dialog(Space::new().width(Fill).height(Fill), true)
        .title(t.restart_to_update)
        .description(message)
        .on_close(false)
        .footer_buttons(|fill| {
            [
                (t.update_later, ButtonStyle::Plain, false),
                (t.restart_now, ButtonStyle::Primary, true),
            ]
            .map(|(label, variant, confirmed)| {
                let button = style::control(label, variant)
                    .size(Size::Sm)
                    .on_press(confirmed);
                if fill {
                    button.width(Fill).into()
                } else {
                    button.into()
                }
            })
            .into()
        })
        .into()
}

struct Desktop {
    #[cfg(windows)]
    pending_activation: Option<activation::OpenWorkspace>,
    notifications: notifications::Notifications,
    userdata: PathBuf,
    activation_errors: mpsc::Sender<io::Error>,
    backend: Backend,
    workbench: Workbench,
    remotes: std::collections::BTreeMap<u64, workbench::remote::Workspace>,
    switcher: ice_desktop_environments::State,
    sessions: Option<sessions::Dialog>,
    migrations: sessions::Migrations,
    usage: usage::Usage,
    settings: Settings,
    updater: updates::Updater,
    windows: Windows,
    motion_clock: motion::Clock,
    diagnostics: memory::Diagnostics,
    update_dialog_presence: motion::Presence,
    closing: bool,
    #[cfg(windows)]
    accessibility: accessibility::Bridge<workbench::Message>,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct StartupSettings {
    language: i18n::Language,
    log_level: ice::logging::LogLevel,
}

pub fn run(paths: RuntimePaths, workspace: Option<PathBuf>) -> Result<(), Box<dyn Error>> {
    run_with_log_level(paths, workspace, None)
}

pub fn run_with_log_level(
    paths: RuntimePaths,
    workspace: Option<PathBuf>,
    level: Option<ice::logging::LogLevel>,
) -> Result<(), Box<dyn Error>> {
    let (activation_errors, errors) = mpsc::channel();
    let config = ConfigFile::user()?;
    let startup = config
        .read_section::<StartupSettings>("desktop")
        .ok()
        .flatten()
        .unwrap_or_default();
    let component = ice::logging::Component::Desktop(startup.log_level);
    let _logs = ice::logging::init(&paths.userdata_dir(), component, level);
    let startup_locale = startup.language.resolve(i18n::detect_system_locale());
    let boot = move || {
        let userdata = paths.userdata_dir();
        #[cfg(windows)]
        let (accessibility, listen) = accessibility::Bridge::new();
        let mut settings = Settings::load(&userdata, config.clone(), updates::build_channel());
        let updater = updates::Updater::new(settings.desktop_updates.channel());
        settings.desktop_updates = updater.status();
        if let Some(backends) = settings.preferences.render_engine.backends() {
            iced_renderer::set_default_backends(backends);
        }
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
        let check_updates = updater.startup().map(Message::Update);
        let background = settings
            .load_background()
            .map(|message| Message::Workbench(workbench::Message::Settings(message)));
        let refresh_cli = settings
            .refresh_cli_command()
            .map(|message| Message::Workbench(workbench::Message::Settings(message)));
        let migrations = sessions::Migrations::load(&userdata);
        let mut desktop = Desktop {
            #[cfg(windows)]
            pending_activation: None,
            notifications: Default::default(),
            settings,
            updater,
            userdata,
            activation_errors: activation_errors.clone(),
            backend: Backend::default(),
            workbench,
            remotes: Default::default(),
            switcher: Default::default(),
            sessions: None,
            migrations,
            usage: usage::Usage::default(),
            windows,
            motion_clock: motion::Clock::default(),
            diagnostics: Default::default(),
            update_dialog_presence: motion::Presence::closed(motion::SpringParams::GENTLE),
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
                background,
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
            // Charts antialias locally to avoid iced_wgpu's full-window MSAA resolve.
            antialiasing: false,
            ..Default::default()
        })
        .title(Desktop::title)
        .theme(Desktop::theme)
        .subscription(|desktop: &Desktop| {
            let subscriptions = iced::Subscription::batch([
                if desktop.settings.preferences.memory_diagnostics {
                    iced::Subscription::run(ice_desktop_platform::memory::samples)
                        .map(Message::Memory)
                } else {
                    iced::Subscription::none()
                },
                Windows::subscription().map(Message::Window),
                desktop.migrations.subscription(),
                iced::Subscription::run(html_render::changes).map(|_| Message::HtmlFrame),
                desktop.updater.subscription().map(Message::Update),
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
                iced::Subscription::batch(desktop.remotes.iter().map(|(&generation, remote)| {
                    remote
                        .workbench
                        .sidebar
                        .subscription(&remote.backend.workspace)
                        .with(generation)
                        .map(|(id, message)| {
                            Desktop::workspace_message(
                                Some(id),
                                workbench::Message::Sidebar(message),
                            )
                        })
                })),
                if desktop.is_animating() || desktop.windows.needs_startup_frame() {
                    window::frames().map(Message::Frame)
                } else {
                    iced::Subscription::none()
                },
            ]);
            if desktop.settings.preferences.memory_diagnostics {
                desktop.diagnostics.subscriptions.set(subscriptions.units());
            }
            subscriptions
        })
        .shadcn_iced()
        .default_font(style::default_font(startup_locale))
        .run()
        .inspect_err(|_| tracing::error!("desktop event loop failed"))?;
    if let Ok(error) = errors.try_recv() {
        tracing::error!("desktop activation failed");
        return Err(error.into());
    }
    tracing::info!("desktop stopped");
    Ok(())
}

impl Desktop {
    fn finish_activation(&mut self, command: activation::OpenWorkspace) -> Task<Message> {
        if command.completed.is_closed() {
            return Task::none();
        }
        self.select_workspace(None);
        let open = self
            .workbench
            .open(command.path, &self.backend)
            .map(Message::Workbench);
        let _ = command.completed.send(Ok(()));
        Task::batch([open, self.windows.focus_main().map(Message::Window)])
    }

    fn title(&self, _: window::Id) -> String {
        if let Some(remote) = self.active_remote()
            && let Some(environment) = remote.backend.environment()
        {
            return format!("ICE Code Desktop - {}", environment.name);
        }
        match self.workbench.current_path() {
            Some(path) => format!("ICE Code Desktop - {}", path.display()),
            None => "ICE Code Desktop".to_owned(),
        }
    }

    fn theme(&self, _: window::Id) -> Theme {
        self.settings.app_theme.theme()
    }

    fn is_animating(&self) -> bool {
        let workspace_animating = if self.settings.remote_selected() && !self.settings.is_mounted()
        {
            self.active_remote()
                .is_some_and(|remote| remote.workbench.is_animating())
        } else {
            self.workbench.is_animating()
        };
        workspace_animating
            || self.usage.is_animating()
            || self.settings.is_animating()
            || self.update_dialog_presence.is_animating()
    }

    fn sync_top_modal_presences(&mut self) {
        let confirming = self.settings.desktop_updates.confirming();
        if self.update_dialog_presence.is_open() != confirming {
            self.update_dialog_presence.set_open(confirming);
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        if let Message::Memory(sample) = message {
            if !self.closing && self.settings.preferences.memory_diagnostics {
                self.log_memory(sample);
            }
            return Task::none();
        }
        if self.settings.preferences.memory_diagnostics {
            self.diagnostics.updates = self.diagnostics.updates.saturating_add(1);
        }
        if let Message::Frame(now) = message {
            let reveal = self.windows.on_frame().map(Message::Window);
            if !self.is_animating() {
                self.motion_clock.reset();
                return reveal;
            }
            let dt = self.motion_clock.tick(now);
            let local = self.workbench.advance_motion(dt).map(Message::Workbench);
            let remote = self
                .settings
                .active_connection()
                .and_then(|id| self.remotes.get_mut(&id))
                .map_or_else(Task::none, |workspace| {
                    let generation = workspace.generation;
                    workspace.workbench.advance_motion(dt).map(move |m| {
                        Message::Remote(generation, workbench::remote::Event::Workbench(m))
                    })
                });
            self.settings.advance_motion(dt);
            self.usage.advance_motion(dt);
            self.update_dialog_presence.step(dt);
            if !self.is_animating() {
                self.motion_clock.reset();
            }
            return Task::batch([local, remote, reveal]);
        }
        let was_animating = self.is_animating();
        #[cfg(windows)]
        let refresh = !matches!(&message, Message::Accessibility(_)) && !self.closing;
        let mode = self.settings.preferences.notification_mode;
        let task = self.dispatch(message);
        let task = if let Some(open) = self.open_ready_session() {
            Task::batch([task, open])
        } else {
            task
        };
        self.backend
            .workspace
            .threads
            .maintain_cache(self.workbench.selected_thread_id());
        self.settings.sync_theme(&self.backend.workspace.themes);
        self.sync_top_modal_presences();
        if !was_animating && self.is_animating() {
            self.motion_clock.arm(iced::time::Instant::now());
        } else if !self.is_animating() {
            self.motion_clock.reset();
        }
        if mode != self.settings.preferences.notification_mode {
            self.notifications.clear();
        }
        #[cfg(windows)]
        if refresh && !self.closing && self.accessibility.active {
            let poll = self.dispatch(Message::Accessibility(accessibility::Event::Poll));
            return Task::batch([task, poll]);
        }
        task
    }

    fn dispatch(&mut self, message: Message) -> Task<Message> {
        if self.closing {
            return Task::none();
        }
        match message {
            Message::Update(event) => self.handle_update_event(event),
            Message::Sessions(event) => self.update_sessions(event),
            Message::Usage(event) => {
                let save = matches!(
                    event,
                    usage::Message::Metric(_)
                        | usage::Message::Period(_)
                        | usage::Message::Provider(_)
                );
                let action = self.usage.update(event);
                if save {
                    self.settings
                        .save_usage_preferences(self.usage.preferences());
                    if let Some(error) = self.settings.take_error() {
                        self.workbench.show_settings_error(error);
                    }
                }
                self.backend.usage_task(action).map(Message::Usage)
            }
            Message::Notification(event) => self.notification_event(event),
            #[cfg(windows)]
            Message::Accessibility(event) => {
                let remote = self
                    .settings
                    .active_connection()
                    .filter(|_| !self.settings.is_open())
                    .and_then(|id| self.remotes.get(&id));
                let (workbench, backend) = remote
                    .map_or((&self.workbench, &self.backend), |remote| {
                        (&remote.workbench, &remote.backend)
                    });
                let remote_generation = remote.map(|workspace| workspace.generation);
                self.accessibility
                    .update(
                        event,
                        self.windows.main,
                        || workbench.accessible_controls(backend),
                        Workbench::accessible_value,
                    )
                    .map(move |event| match event {
                        accessibility::Output::Bridge(e) => Message::Accessibility(e),
                        accessibility::Output::Message(m) => {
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
                backend::Action::AccessChanged => {
                    self.settings.sharing.sync_clients(&self.backend.clients);
                    Task::none()
                }
                backend::Action::ProvidersChanged => {
                    if let Some(providers) = &self.backend.providers {
                        self.settings.sync_local_providers(providers);
                    }
                    self.sync_usage()
                }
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
                    self.settings.sharing.sync_clients(&self.backend.clients);
                    self.sync_shared_environments();
                    let restore = self.backend.environment().map_or_else(Task::none, |local| {
                        self.settings
                            .restore_connections(&self.userdata, local.id)
                            .map(|m| Message::Workbench(workbench::Message::Settings(m)))
                    });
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
                        restore,
                        self.sync_usage(),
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
                backend::Action::WorkspaceChanged(completed, icons) => {
                    if self.settings.preferences.in_app_notifications {
                        self.workbench.notify_completed_turns(&completed);
                    }
                    Task::batch([
                        self.sync_usage(),
                        icons.map(Message::Backend),
                        self.notifications
                            .local(
                                &self.backend.workspace,
                                self.settings.preferences.notification_mode,
                            )
                            .map(Message::Notification),
                        self.workbench
                            .sync_workspace(
                                &self.backend,
                                self.settings.preferences.auto_settle_threads,
                            )
                            .map(Message::Workbench),
                    ])
                }
            },
            Message::Environment(event) => self.environment_event(event),
            Message::Remote(generation, event) => {
                let Some(workspace) = self.remotes.get_mut(&generation) else {
                    return Task::none();
                };
                let task = match event {
                    workbench::remote::Event::Thread { watch, id, result } => {
                        workspace.detail(watch, id, result)
                    }
                    workbench::remote::Event::RetryThread(token) => workspace.retry_thread(token),
                    workbench::remote::Event::Workbench(message) => {
                        // In All environments a remote sidebar also lists this computer.
                        // Never synchronously load its cold history while drawing a row.
                        let local_search = if self.switcher.filter.is_none()
                            && let workbench::Message::Sidebar(workbench::sidebar::Message::Search(
                                query,
                            )) = &message
                        {
                            workspace
                                .workbench
                                .search_local_history(query.clone(), &self.backend.workspace)
                        } else {
                            Task::none()
                        };
                        let result = workspace.update(message, &mut self.settings);
                        let task = match result {
                            workbench::Action::OpenUsage => return self.open_usage(),
                            workbench::Action::Navigate(action) => return self.navigate(action),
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
                                if let Some(connection) =
                                    self.settings.connections().get(&generation)
                                    && connection.online
                                    && let Some(snapshot) = &connection.snapshot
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
                                    let remote = connection.remote.clone();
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
                        Task::batch([
                            task,
                            local_search.map(workbench::remote::Event::Workbench),
                            workspace.subscribe(),
                        ])
                    }
                };
                task.map(move |event| Message::Remote(generation, event))
            }
            Message::Workbench(message) => {
                let snapshot = match &message {
                    workbench::Message::Settings(settings::Message::Provider(
                        settings::providers::Message::RemoteSnapshot(generation, _),
                    )) => Some(*generation),
                    _ => None,
                };
                let settings_event = matches!(
                    message,
                    workbench::Message::Settings(
                        settings::Message::Provider(_) | settings::Message::Sharing(_)
                    )
                );
                let previous = self.active_identity();
                let task = match self
                    .workbench
                    .update(message, &self.backend, &mut self.settings)
                {
                    workbench::Action::OpenUsage => return self.open_usage(),
                    workbench::Action::Navigate(action) => return self.navigate(action),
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
                if settings_event {
                    return Task::batch([task, self.sync_connections(snapshot, previous)]);
                }
                task
            }
            Message::Window(message) => self.update_window(message),
            Message::Frame(_) | Message::HtmlFrame | Message::Memory(_) => Task::none(),
        }
    }

    fn handle_update_event(&mut self, event: updates::Event) -> Task<Message> {
        if matches!(event, updates::Event::InstallerStarted(Ok(()))) && self.updater.installing() {
            return self.shutdown().chain(iced::exit());
        }
        let task = self.updater.update(event, &self.backend.workspace);
        let status = self.updater.status();
        if let Some(error) = &status.error
            && self.settings.desktop_updates.error.as_ref() != Some(error)
        {
            self.workbench.show_settings_error(error.clone());
        }
        self.settings.desktop_updates = status;
        task.map(Message::Update)
    }

    fn update_settings(&mut self, action: settings::Action) -> Task<Message> {
        if let Some(error) = self.settings.take_error() {
            self.workbench.show_settings_error(error);
        }
        match action {
            settings::Action::Sharing(message) => self
                .backend
                .update_sharing(&mut self.settings.sharing, message)
                .map(|m| Message::Workbench(workbench::Message::Settings(m))),
            settings::Action::DesktopUpdate(command) => {
                self.handle_update_event(updates::Event::Command(command))
            }
            settings::Action::UpdateChannel(channel) => {
                self.handle_update_event(updates::Event::ChangeChannel(channel))
            }
            settings::Action::None => Task::none(),
            settings::Action::Task(task) => {
                task.map(|message| Message::Workbench(workbench::Message::Settings(message)))
            }
            settings::Action::OpenThread(id) => {
                if !self.select_workspace(None) {
                    return Task::none();
                }
                self.workbench
                    .open_thread_from_settings(id, &self.backend)
                    .map(Message::Workbench)
            }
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
                let session = self.backend.session.clone();
                Task::perform(
                    request.execute(async move |id, operation| {
                        let session = session
                            .ok_or_else(|| io::Error::other("Local environment unavailable"))?;
                        session.antigravity_action(id, operation).await
                    }),
                    |result| {
                        Message::Workbench(workbench::Message::Settings(
                            settings::Message::Provider(settings::providers::Message::Antigravity(
                                result,
                            )),
                        ))
                    },
                )
            }
            settings::Action::ConfigureProvider(change, ticket) => {
                let session = self.backend.session.clone();
                let unavailable = i18n::updates().local_service_unavailable;
                Task::perform(
                    async move {
                        let session = session.ok_or_else(|| unavailable.to_owned())?;
                        backend::apply_provider(change, &session)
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
        if self.sessions.is_some()
            && let windows::Message::KeyPress(id, press) = &message
            && self.windows.is_main(*id)
        {
            if press.key == iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape) {
                return self.update_sessions(sessions::Event::Close);
            }
            return Task::none();
        }
        if let windows::Message::Focus(id, focused) = &message
            && self.windows.is_main(*id)
        {
            tracing::debug!(focused, "main window focus changed");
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
        if let windows::Message::KeyPress(id, press) = &message
            && self.windows.is_main(*id)
            && !self.remotes.is_empty()
            && !self.usage.is_mounted()
            && self.notifications.guide.is_none()
        {
            if let Some(event) = self.switcher.key(&press.key, press.modifiers) {
                if press.repeat && !matches!(event, ice_desktop_environments::Event::Step(_)) {
                    return Task::none();
                }
                return self.environment_event(event);
            }
            if self.switcher.is_open() {
                return Task::none();
            }
        }
        let generation = self.settings.active_connection();
        let active = generation
            .and_then(|id| self.remotes.get(&id))
            .map_or(&self.workbench, |workspace| &workspace.workbench);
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
            return Task::done(Self::workspace_message(generation, message));
        }
        match self.windows.update(
            message,
            &self.settings.keybindings,
            windows::ShortcutContext {
                usage_open: self.usage.is_open(),
                find_bar_open: active.find_bar_open(),
                palette_open: active.palette_open(),
            },
        ) {
            windows::Action::Task(task) => task.map(Message::Window),
            windows::Action::ScaleFactor(scale) => {
                self.settings.window_scale_factor = scale;
                Task::none()
            }
            windows::Action::Shortcut(shortcut) => {
                if self.usage.is_open() {
                    return self
                        .usage
                        .shortcut(shortcut)
                        .map_or_else(Task::none, |event| Task::done(Message::Usage(event)));
                }
                let target = generation.filter(|_| !self.settings.is_open());
                let Some((workbench, backend)) = self.workspace(target) else {
                    return Task::none();
                };
                let sidebar = self.sidebar_view(target, workbench, backend);
                workbench
                    .shortcut_with_sidebar(shortcut, backend, &sidebar)
                    .map_or_else(Task::none, |message| {
                        Task::done(Self::workspace_message(target, message))
                    })
            }
            windows::Action::Modifiers(modifiers) => {
                self.workbench.set_modifiers(modifiers);
                for workspace in self.remotes.values_mut() {
                    workspace.workbench.set_modifiers(modifiers);
                }
                Task::none()
            }
            windows::Action::Quit if self.updater.installing() => Task::none(),
            windows::Action::Quit => self.shutdown().chain(iced::exit()),
        }
    }

    fn shutdown(&mut self) -> Task<Message> {
        tracing::info!("desktop shutting down");
        html_render::shutdown();
        self.closing = true;
        self.notifications.clear();
        if let Err(error) = self.settings.save_window(self.windows.saved_state()) {
            tracing::warn!(kind = ?error.kind(), "could not save window bounds");
        }
        if self.backend.session.is_some() {
            let tabs = self.workbench.saved_right_panel(&self.backend.workspace);
            if let Err(error) = self.settings.save_right_panel_tabs(tabs) {
                tracing::warn!(kind = ?error.kind(), "could not save right panel tabs");
            }
        }
        self.backend.shutdown().map(Message::Backend)
    }

    fn notification_event(&mut self, event: notifications::Event) -> Task<Message> {
        use notifications::{Event, Target};
        match event {
            Event::GuideLoaded(g, key, result) => {
                if self.remotes.contains_key(&g) {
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
                        let Some(connection) =
                            self.settings.connections().get(&g).filter(|c| c.online)
                        else {
                            return Task::none();
                        };
                        let remote = &connection.remote;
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
                    Target::Thread(env, id) => self.open_workspace_thread(env, id),
                };
                Task::batch([self.windows.focus_main().map(Message::Window), open])
            }
        }
    }
    fn view(&self, id: window::Id) -> Element<'_, Message> {
        if self.settings.preferences.memory_diagnostics {
            let views = &self.diagnostics.views;
            views.set(views.get().saturating_add(1));
        }
        self.settings.preferences.typography.apply_ui();
        let colors = self.settings.app_theme.colors();
        let picker = self
            .switcher
            .is_open()
            .then(|| self.overview())
            .flatten()
            .and_then(|overview| {
                let viewport = self.windows.main_size;
                let workbench = self
                    .active_remote()
                    .map_or(&self.workbench, |remote| &remote.workbench);
                let list = workbench.sidebar.thread_list_span(viewport.width);
                overview.picker(viewport, list, colors)
            });
        let usage_mounted = self.usage.is_mounted() && self.windows.is_main(id);
        let sessions = self.sessions.as_ref().filter(|_| self.windows.is_main(id));
        let mut layers = iced::widget::Stack::new().push(motion::inert(
            picker.is_none() && !usage_mounted && sessions.is_none(),
            self.workspace_view(id),
        ));
        if usage_mounted {
            let overlay = self.usage.overlay(
                self.windows.main_size,
                self.settings.window_scale_factor,
                colors,
            );
            layers = layers.push(tab_order(overlay.map(Message::Usage)));
        }
        if let Some(picker) = picker {
            layers = layers.push(picker.map(Message::Environment));
        }
        if let Some(sessions) = sessions {
            layers = layers.push(tab_order(sessions.view(colors).map(Message::Sessions)));
        } else if self.windows.is_main(id)
            && !usage_mounted
            && !self.settings.is_mounted()
            && !self.switcher.is_open()
            && let Some(pending) = self.migrations.view()
        {
            layers = layers.push(pending);
        }
        if self.update_dialog_presence.is_mounted()
            && let Some(dialog) = self
                .updater
                .confirmation_message(&self.backend.workspace)
                .map(update_confirmation)
        {
            let progress = self.update_dialog_presence.progress();
            let open = self.update_dialog_presence.is_open();
            let modal = motion::modal_reveal(
                progress,
                open,
                dialog.map(|confirmed| Message::Update(updates::Event::Confirmed(confirmed))),
            );
            layers = layers.push(modal);
        } else if let Some((key, record)) = self.notifications.guide.as_ref() {
            let mut content = column![].spacing(10);
            let t = i18n::updates();
            if let Some(run) = record.run.as_ref().filter(|r| r["_tag"] == "Failed") {
                content =
                    content.push(text(run["detail"].as_str().unwrap_or(t.notif_guide_failed)));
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
            let modal: Element<'_, notifications::Event> = shadcn_iced::dialog::dialog(
                Space::new().width(iced::Fill).height(iced::Fill),
                true,
            )
            .title(t.review_guide_title)
            .description(key.clone())
            .width(640.0)
            .content(iced::widget::scrollable(content).height(iced::Length::Shrink))
            .on_close(notifications::Event::CloseGuide)
            .into();
            layers = layers.push(modal.map(Message::Notification));
        }
        layers.into()
    }

    fn workspace_view(&self, id: window::Id) -> Element<'_, Message> {
        if !self.windows.is_main(id) {
            return Space::new().into();
        }
        if !self.settings.is_mounted()
            && let Some(remote) = self.active_remote()
        {
            let generation = remote.generation;
            return tab_order(
                remote
                    .workbench
                    .view_with_sidebar(
                        &remote.backend,
                        &self.settings,
                        self.windows.main_size,
                        self.windows.main_maximized,
                        self.sidebar_view(Some(generation), &remote.workbench, &remote.backend),
                    )
                    .map(move |m| {
                        Message::Remote(generation, workbench::remote::Event::Workbench(m))
                    }),
            )
            .into();
        }
        if self.settings.remote_selected() && !self.settings.is_mounted() {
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
                .view_with_sidebar(
                    &self.backend,
                    &self.settings,
                    self.windows.main_size,
                    self.windows.main_maximized,
                    self.sidebar_view(None, &self.workbench, &self.backend),
                )
                .map(Message::Workbench),
        )
        .into()
    }
}

#[cfg(test)]
mod visual_snapshot_tests {
    use std::{collections::VecDeque, fs, io, path::Path, process::Command};

    use ice::{
        config::ConfigFile,
        orchestration::{
            Activity, ActivityKind, ActivityStatus, ModelSelection, RunStatus, Workspace,
        },
    };
    use ice_code_server::local::Session;
    use iced::{
        Event, Pixels, Point, Rectangle, Renderer, Size, Task, Theme, Vector,
        advanced::{
            Renderer as _, Shell, clipboard,
            layout::{Layout, Limits},
            mouse, overlay,
            renderer::{self, Headless},
            widget::{Id, Operation, Tree},
        },
        futures::StreamExt,
    };

    use super::{
        backend::Backend,
        i18n::{Language, Locale, LocaleGuard},
        settings::{self, Settings},
        style::Appearance,
        workbench::{self, SavedPanel, Workbench},
    };

    const SNAPSHOT_WIDTH: u32 = 1440;
    const SNAPSHOT_HEIGHT: u32 = 900;

    #[derive(Default)]
    struct TextFinder {
        entries: Vec<(String, Rectangle)>,
    }

    impl Operation for TextFinder {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }

        fn text(&mut self, _: Option<&Id>, bounds: Rectangle, text: &str) {
            self.entries.push((text.to_owned(), bounds));
        }
    }

    impl TextFinder {
        fn center_containing(&self, needle: &str) -> Option<Point> {
            self.entries
                .iter()
                .find(|(label, _)| label.contains(needle))
                .map(|(_, bounds)| bounds.center())
        }
    }

    fn load_desktop_fonts() -> Result<(), Box<dyn std::error::Error>> {
        let mut fonts = iced::advanced::graphics::text::font_system()
            .write()
            .map_err(|_| "could not lock font system")?;
        for font in shadcn_iced::font::all() {
            fonts.load_font(font);
        }
        Ok(())
    }

    async fn drain_workbench_tasks(
        workbench: &mut Workbench,
        initial: Task<workbench::Message>,
        backend: &Backend,
        settings: &mut Settings,
    ) {
        let mut queue = VecDeque::from([initial]);
        while let Some(task) = queue.pop_front() {
            if let Some(mut stream) = iced_runtime::task::into_stream(task) {
                while let Some(action) = stream.next().await {
                    if let iced_runtime::Action::Output(message) = action
                        && let workbench::Action::Task(next) =
                            workbench.update(message, backend, settings)
                    {
                        queue.push_back(next);
                    }
                }
            }
        }
    }

    async fn click_text_in_workbench(
        renderer: &Renderer,
        workbench: &mut Workbench,
        backend: &Backend,
        settings: &mut Settings,
        viewport: Size,
        needle: &str,
    ) {
        let bounds = Rectangle::with_size(viewport);
        let mut messages = Vec::new();
        {
            settings.preferences.typography.apply_ui();
            let mut element = workbench.view(backend, settings, viewport, false);
            let mut tree = Tree::new(&element);
            let widget = element.as_widget_mut();
            let node = widget.layout(&mut tree, renderer, &Limits::new(viewport, viewport));
            let layout = Layout::new(&node);
            let mut finder = TextFinder::default();
            widget.operate(&mut tree, layout, renderer, &mut finder);
            let Some(point) = finder.center_containing(needle) else {
                return;
            };
            let cursor = mouse::Cursor::Available(point);
            for event in [
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ] {
                let mut shell = Shell::new(&mut messages);
                widget.update(
                    &mut tree,
                    &event,
                    layout,
                    cursor,
                    renderer,
                    &mut clipboard::Null,
                    &mut shell,
                    &bounds,
                );
            }
        }
        for message in messages {
            if let workbench::Action::Task(task) = workbench.update(message, backend, settings) {
                drain_workbench_tasks(workbench, task, backend, settings).await;
            }
        }
    }

    fn build_mock_backend() -> Result<Backend, Box<dyn std::error::Error>> {
        let mut workspace = Workspace::default();
        workspace.add_project(
            "proj-icecode".into(),
            std::path::PathBuf::from("D:/dev/icecode"),
            "icecode".into(),
            None,
        )?;
        workspace.add_project(
            "proj-runtime".into(),
            std::path::PathBuf::from("D:/dev/t3-runtime"),
            "t3-runtime".into(),
            None,
        )?;
        workspace.add_project(
            "proj-docs".into(),
            std::path::PathBuf::from("D:/dev/docs-site"),
            "docs-site".into(),
            None,
        )?;

        let model = ModelSelection {
            instance_id: "claude".into(),
            model: "claude-sonnet-4-5".into(),
        };

        workspace.open_thread(
            "thread-ui".into(),
            "proj-icecode".into(),
            "Refine desktop surface hierarchy and motion engine".into(),
            model.clone(),
        )?;
        {
            let thread = workspace.thread_mut("thread-ui")?;
            thread.branch = Some("feat/ui-ux".into());
            thread.begin(
                "msg-1".into(),
                "Audit the five-tier neutral surface palette, inset paper canvas, and Windows CJK typography.".into(),
                None,
            )?;
            let run = &mut thread.runs[0];
            run.start();
            run.record_activity(Activity {
                id: "act-search".into(),
                kind: ActivityKind::Search,
                title: "Inspect style.rs and motion.rs tokens".into(),
                status: ActivityStatus::Completed,
                detail: Some("Matched 18 surface and spring definitions".into()),
                read_paths: vec!["crates/desktop/src/app/style.rs".into()],
            });
            run.record_activity(Activity {
                id: "act-edit".into(),
                kind: ActivityKind::Edit,
                title: "Update surface hierarchy & spring presence".into(),
                status: ActivityStatus::Completed,
                detail: Some("crates/desktop/src/app/motion.rs".into()),
                read_paths: Vec::new(),
            });
            run.record_activity(Activity {
                id: "act-cmd".into(),
                kind: ActivityKind::Command,
                title: "cargo test -p ice-desktop".into(),
                status: ActivityStatus::Completed,
                detail: Some("85 passed; 0 failed".into()),
                read_paths: Vec::new(),
            });
            run.update_reply(
                "reply-1".into(),
                "Updated the desktop token architecture and inset paper canvas with zero breaking changes.\n\n### Summary of Changes\n\n- Established the **5-tier pure neutral surface hierarchy** (`Chrome -> Canvas -> SurfaceSubtle -> Surface -> Elevated`) with `1px` translucent hairline borders.\n- Docked the Workspace Details Inspector full-height while keeping the new-session draft page optically centered.\n\n| Surface Layer | Light | Graphite | Forest |\n| --- | --- | --- | --- |\n| Chrome (`sidebar`) | `#F2F3F5` | `#101216` | `#0E1713` |\n| Canvas (`background`) | `#FFFFFF` | `#16191F` | `#13201A` |\n| Card (`surface`) | `#FFFFFF` | `#1F242D` | `#1B2D25` |\n| Popover (`elevated`) | `#FFFFFF` | `#262C37` | `#22382E` |\n\n```rust\nlet font = style::ui_font_semibold();\nlet emblem = brand::draft_emblem(cs);\n```",
                true,
            );
            run.diff = Some(
                concat!(
                    "diff --git a/crates/desktop/src/app/style.rs b/crates/desktop/src/app/style.rs\n",
                    "--- a/crates/desktop/src/app/style.rs\n",
                    "+++ b/crates/desktop/src/app/style.rs\n",
                    "@@ -17,3 +17,4 @@\n",
                    "-pub(super) const TEXT_SIZE: u32 = 10;\n",
                    "+pub(super) const TEXT_SIZE: u32 = 13;\n",
                    "+    pub(super) const DISPLAY: f32 = 26.0;\n",
                )
                .into(),
            );
            run.finish(RunStatus::Completed, None);
        }

        workspace.open_thread(
            "thread-running".into(),
            "proj-icecode".into(),
            "Stream diff parser benchmarks".into(),
            model.clone(),
        )?;
        {
            let thread = workspace.thread_mut("thread-running")?;
            thread.begin(
                "msg-run".into(),
                "Profile git diff rendering under large patches".into(),
                None,
            )?;
            let run = &mut thread.runs[0];
            run.start();
            run.record_activity(Activity {
                id: "act-bench".into(),
                kind: ActivityKind::Command,
                title: "Running patch layout benchmarks".into(),
                status: ActivityStatus::Running,
                detail: None,
                read_paths: Vec::new(),
            });
        }

        workspace.open_thread(
            "thread-unread".into(),
            "proj-runtime".into(),
            "Fix MCP stdio reconnect backoff".into(),
            ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-5".into(),
            },
        )?;
        {
            let thread = workspace.thread_mut("thread-unread")?;
            thread.begin("msg-u".into(), "Audit reconnect jitter".into(), None)?;
            let run = &mut thread.runs[0];
            run.start();
            run.update_reply("reply-u".into(), "Reconnect backoff stabilized.", true);
            run.finish(RunStatus::Completed, None);
            thread.metadata.unread = true;
        }

        workspace.open_thread(
            "thread-docs".into(),
            "proj-docs".into(),
            "Update keyboard shortcut reference".into(),
            model,
        )?;

        let mut backend = Backend::default();
        backend.workspace = workspace;
        Ok(backend)
    }

    fn build_live_diff_backend(
        temp_root: &Path,
    ) -> Result<(Backend, String, String), Box<dyn std::error::Error>> {
        let repo = temp_root.join("icecode-repo");
        fs::create_dir_all(repo.join("src"))?;
        let run_git = |args: &[&str]| -> io::Result<()> {
            let output = Command::new("git")
                .current_dir(&repo)
                .args([
                    "-c",
                    "user.name=IceCode",
                    "-c",
                    "user.email=dev@icecode.local",
                    "-c",
                    "commit.gpgSign=false",
                ])
                .args(args)
                .output()?;
            if !output.status.success() {
                return Err(io::Error::other(
                    String::from_utf8_lossy(&output.stderr).into_owned(),
                ));
            }
            Ok(())
        };
        run_git(&["init", "-b", "feat/ui-ux"])?;
        fs::write(
            repo.join("src/motion.rs"),
            "pub const EXIT_SPEED: f32 = 1.0;\npub fn backdrop_alpha(p: f32) -> f32 {\n    p * 0.4\n}\n",
        )?;
        fs::write(
            repo.join("src/style.rs"),
            "pub const PANEL_RADIUS: f32 = 9.0;\npub const STOP_BG: u32 = 0xf2ac9f;\n",
        )?;
        run_git(&["add", "."])?;
        run_git(&["commit", "-m", "baseline ui tokens"])?;

        fs::write(
            repo.join("src/motion.rs"),
            "pub const EXIT_SPEED: f32 = 1.54;\npub fn backdrop_alpha(p: f32, dark: bool) -> f32 {\n    let max = if dark { 0.52 } else { 0.26 };\n    p.clamp(0.0, 1.0) * max\n}\n",
        )?;
        fs::write(
            repo.join("src/style.rs"),
            "pub const PANEL_RADIUS: f32 = 12.0;\npub const STOP_BG: u32 = 0xd64545;\npub const STOP_FG: u32 = 0xffffff;\n",
        )?;

        let config = ConfigFile::new(temp_root.join("live-settings.toml"));
        let disabled = ["codex", "claude", "opencode", "pi"]
            .map(|provider| {
                format!("[providers.{provider}]\ndriver = \"{provider}\"\nenabled = false\n")
            })
            .concat();
        fs::write(config.path(), disabled)?;
        let session = Session::open_with_config(&temp_root.join("live-state"), config)?;
        let project = session.open_project(&repo, temp_root)?;
        let project_id = project.id.clone();

        let mut workspace = Workspace::default();
        workspace.projects.insert(project_id.clone(), project);

        let model = ModelSelection {
            instance_id: "claude".into(),
            model: "claude-sonnet-4-5".into(),
        };
        workspace.open_thread(
            "thread-live".into(),
            project_id.clone(),
            "Verify right-panel diff gutter and stop button contrast".into(),
            model.clone(),
        )?;
        {
            let thread = workspace.thread_mut("thread-live")?;
            thread.branch = Some("feat/ui-ux".into());
            thread.begin(
                "msg-live".into(),
                "Inspect the right-panel Diff view while streaming a live validation turn so we can verify the capsule tabs, line-number gutter, breathing indicator, and high-contrast stop button.".into(),
                None,
            )?;
            let run = &mut thread.runs[0];
            run.start();
            run.record_activity(Activity {
                id: "act-live-read".into(),
                kind: ActivityKind::Search,
                title: "Read right_panel/patch.rs and composer/primary_action.rs".into(),
                status: ActivityStatus::Completed,
                detail: None,
                read_paths: vec!["crates/desktop/src/app/workbench/right_panel/patch.rs".into()],
            });
            run.update_reply(
                "reply-live".into(),
                "Checking the Diff line-number gutter alignment and confirming the `32×32` Stop button maintains > 4.8:1 contrast on Graphite and Forest themes…",
                true,
            );
            run.record_activity(Activity {
                id: "act-live-cmd".into(),
                kind: ActivityKind::Command,
                title: "cargo test -p ice-desktop --all-targets".into(),
                status: ActivityStatus::Running,
                detail: None,
                read_paths: Vec::new(),
            });
        }

        workspace.open_thread(
            "thread-prev".into(),
            project_id.clone(),
            "Audit motion spring presets".into(),
            model,
        )?;

        let mut backend = Backend::default();
        backend.session = Some(session);
        backend.workspace = workspace;
        Ok((backend, project_id, "thread-live".into()))
    }

    fn render_and_save<M>(
        renderer: &mut Renderer,
        mut element: iced::Element<'_, M>,
        theme: &Theme,
        clear_color: iced::Color,
        text_color: iced::Color,
        output_path: &Path,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let viewport = Size::new(SNAPSHOT_WIDTH as f32, SNAPSHOT_HEIGHT as f32);
        let bounds = Rectangle::with_size(viewport);
        let mut tree = Tree::new(&element);
        let widget = element.as_widget_mut();
        let node = widget.layout(&mut tree, renderer, &Limits::new(viewport, viewport));
        let layout = Layout::new(&node);
        let style = renderer::Style { text_color };

        renderer.reset(bounds);
        widget.draw(
            &tree,
            renderer,
            theme,
            &style,
            layout,
            mouse::Cursor::Unavailable,
            &bounds,
        );
        if let Some(layer) = widget.overlay(&mut tree, layout, renderer, &bounds, Vector::ZERO) {
            let mut nested = overlay::Nested::new(layer);
            let overlay_node = nested.layout(renderer, viewport);
            let overlay_layout = Layout::new(&overlay_node);
            nested.draw(
                renderer,
                theme,
                &style,
                overlay_layout,
                mouse::Cursor::Unavailable,
            );
        }

        let pixels =
            renderer.screenshot(Size::new(SNAPSHOT_WIDTH, SNAPSHOT_HEIGHT), 1.0, clear_color);
        let image = image::RgbaImage::from_raw(SNAPSHOT_WIDTH, SNAPSHOT_HEIGHT, pixels)
            .ok_or("failed to build RGBA image from headless renderer output")?;
        image.save(output_path)?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "visual snapshot capture"]
    async fn capture_multi_theme_visual_snapshots() -> Result<(), Box<dyn std::error::Error>> {
        let _locale = LocaleGuard::enter(Locale::En);
        load_desktop_fonts()?;
        let out_dir = std::env::var_os("ICECODE_SCREENSHOT_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("icecode-snapshots"));
        std::fs::create_dir_all(&out_dir)?;

        let mut renderer = <Renderer as Headless>::new(
            shadcn_iced::font::sans(),
            Pixels(super::style::TEXT_SIZE as f32),
            Some("tiny-skia"),
        )
        .await
        .ok_or("failed to create tiny-skia headless renderer")?;

        let viewport = Size::new(SNAPSHOT_WIDTH as f32, SNAPSHOT_HEIGHT as f32);
        let temp_userdata = tempfile::tempdir()?;
        let backend = build_mock_backend()?;

        let mut workbench = Workbench::default();
        let mut init_settings = Settings::load_for_test(temp_userdata.path());
        init_settings.preferences.show_details = true;
        let sync_task = workbench.sync(&backend);
        drain_workbench_tasks(&mut workbench, sync_task, &backend, &mut init_settings).await;
        let open_task = workbench.open_thread_from_settings("thread-ui".into(), &backend);
        drain_workbench_tasks(&mut workbench, open_task, &backend, &mut init_settings).await;
        click_text_in_workbench(
            &renderer,
            &mut workbench,
            &backend,
            &mut init_settings,
            viewport,
            "Ran 1 command",
        )
        .await;

        // 1-3: Full workbench snapshots across Light, Forest, and Graphite.
        for (appearance, filename) in [
            (Appearance::Light, "light_workbench.png"),
            (Appearance::Forest, "forest_workbench.png"),
            (Appearance::Graphite, "graphite_workbench.png"),
        ] {
            let mut settings = Settings::load_for_test(temp_userdata.path());
            settings.preferences.appearance = appearance;
            settings.preferences.show_details = true;
            settings.preferences.typography.apply_ui();
            settings.sync_theme(&backend.workspace.themes);
            let theme = settings.app_theme.theme();
            let cs = settings.app_theme.colors();
            let view = workbench.view(&backend, &settings, viewport, false);
            render_and_save(
                &mut renderer,
                view,
                &theme,
                cs.sidebar,
                cs.text,
                &out_dir.join(filename),
            )?;
        }

        // 3b: Full workbench snapshots across all named built-in themes (Light & Dark).
        for &(theme_id, _) in ice::environment::BUILT_IN_THEMES {
            if theme_id == ice::environment::DEFAULT_THEME_ID {
                continue;
            }
            for (mode, mode_label) in [
                (ice::environment::Appearance::Light, "light"),
                (ice::environment::Appearance::Dark, "dark"),
            ] {
                let mut settings = Settings::load_for_test(temp_userdata.path());
                settings.preferences.show_details = true;
                settings.preferences.typography.apply_ui();
                let prefs = ice::environment::ThemePreferences {
                    default_theme: theme_id.to_owned(),
                    default_theme_set_at: "2026-01-01T00:00:00Z".to_owned(),
                    default_appearance: Some(mode),
                    default_appearance_set_at: "2026-01-02T00:00:00Z".to_owned(),
                    ..Default::default()
                };
                settings.sync_theme(&prefs);
                let theme = settings.app_theme.theme();
                let cs = settings.app_theme.colors();
                let view = workbench.view(&backend, &settings, viewport, false);
                render_and_save(
                    &mut renderer,
                    view,
                    &theme,
                    cs.sidebar,
                    cs.text,
                    &out_dir.join(format!("{theme_id}_{mode_label}_workbench.png")),
                )?;
            }
        }

        // 4: Empty state snapshot in Light theme.
        {
            let empty_backend = Backend::default();
            let empty_workbench = Workbench::default();
            let mut settings = Settings::load_for_test(temp_userdata.path());
            settings.preferences.appearance = Appearance::Light;
            settings.preferences.typography.apply_ui();
            settings.sync_theme(&empty_backend.workspace.themes);
            let theme = settings.app_theme.theme();
            let cs = settings.app_theme.colors();
            let view = empty_workbench.view(&empty_backend, &settings, viewport, false);
            render_and_save(
                &mut renderer,
                view,
                &theme,
                cs.sidebar,
                cs.text,
                &out_dir.join("light_empty.png"),
            )?;
        }

        // 5: Settings modal snapshots in Light and Graphite themes.
        for (appearance, filename) in [
            (Appearance::Light, "light_settings.png"),
            (Appearance::Graphite, "graphite_settings.png"),
        ] {
            let mut settings = Settings::load_for_test(temp_userdata.path());
            settings.preferences.appearance = appearance;
            settings.show(None);
            let _ = settings.update(settings::Message::Page(settings::Page::Appearance));
            settings.preferences.typography.apply_ui();
            settings.sync_theme(&backend.workspace.themes);
            let theme = settings.app_theme.theme();
            let cs = settings.app_theme.colors();
            let view = workbench.view(&backend, &settings, viewport, false);
            render_and_save(
                &mut renderer,
                view,
                &theme,
                cs.sidebar,
                cs.text,
                &out_dir.join(filename),
            )?;
        }

        // 6: Right panel (Files + Diff tabs + line-number gutter) + running turn (breathing_dot + Stop button).
        {
            let live_dir = tempfile::tempdir()?;
            let (live_backend, project_id, live_thread_id) =
                build_live_diff_backend(live_dir.path())?;
            let env_id = live_backend
                .session
                .as_ref()
                .ok_or("missing local session for live diff snapshot")?
                .environment()
                .id;
            let mut live_settings = Settings::load_for_test(live_dir.path());
            live_settings.preferences.appearance = Appearance::Graphite;
            live_settings.preferences.show_details = false;
            let saved_panel: SavedPanel = serde_json::from_value(serde_json::json!({
                "scope": {
                    "environment": env_id,
                    "project": project_id,
                    "thread": live_thread_id,
                },
                "tabs": {
                    "layout": "split",
                    "opened": ["files", "diff"],
                    "active": "diff",
                },
            }))?;
            live_settings.save_right_panel_tabs(vec![saved_panel])?;

            let mut live_workbench = Workbench::default();
            live_workbench.restore(&live_settings);
            let sync_task = live_workbench.sync(&live_backend);
            drain_workbench_tasks(
                &mut live_workbench,
                sync_task,
                &live_backend,
                &mut live_settings,
            )
            .await;
            let open_task = live_workbench.open_thread_from_settings(live_thread_id, &live_backend);
            drain_workbench_tasks(
                &mut live_workbench,
                open_task,
                &live_backend,
                &mut live_settings,
            )
            .await;
            click_text_in_workbench(
                &renderer,
                &mut live_workbench,
                &live_backend,
                &mut live_settings,
                viewport,
                "src/motion.rs",
            )
            .await;

            live_settings.preferences.typography.apply_ui();
            live_settings.sync_theme(&live_backend.workspace.themes);
            let theme = live_settings.app_theme.theme();
            let cs = live_settings.app_theme.colors();
            let view = live_workbench.view(&live_backend, &live_settings, viewport, false);
            render_and_save(
                &mut renderer,
                view,
                &theme,
                cs.sidebar,
                cs.text,
                &out_dir.join("graphite_right_panel_stop.png"),
            )?;
        }

        // 7: Chinese Light mode project draft home (`light_draft_zh.png`, 1:1 mirror of Windows user view).
        {
            let zh_dir = tempfile::tempdir()?;
            let videos_root = zh_dir.path().join("videos");
            fs::create_dir_all(&videos_root)?;
            let config = ConfigFile::new(zh_dir.path().join("zh-settings.toml"));
            let disabled = ["codex", "claude", "opencode", "pi"]
                .map(|provider| {
                    format!("[providers.{provider}]\ndriver = \"{provider}\"\nenabled = false\n")
                })
                .concat();
            fs::write(config.path(), disabled)?;
            let session = Session::open_with_config(&zh_dir.path().join("zh-state"), config)?;
            let project = session.open_project(&videos_root, zh_dir.path())?;
            let project_id = project.id.clone();

            let mut zh_workspace = Workspace::default();
            zh_workspace.projects.insert(project_id.clone(), project);
            let zh_model = ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-5.4".into(),
            };
            zh_workspace.open_thread(
                "thread-zh-hello".into(),
                project_id.clone(),
                "你好".into(),
                zh_model.clone(),
            )?;
            zh_workspace.open_thread(
                "thread-zh-batch".into(),
                project_id,
                "批量转码脚本增加 GPU 加速检测".into(),
                zh_model,
            )?;

            let mut zh_backend = Backend::default();
            zh_backend.session = Some(session);
            zh_backend.workspace = zh_workspace;

            let mut zh_settings = Settings::load_for_test(zh_dir.path());
            let _zh_locale = LocaleGuard::enter(Locale::ZhCn);
            zh_settings.preferences.appearance = Appearance::Light;
            let _ = zh_settings.update(settings::Message::DisplayLanguage(Language::ZhCn));
            zh_settings.preferences.typography.apply_ui();

            let mut zh_renderer = <Renderer as Headless>::new(
                super::style::default_font(Locale::ZhCn),
                Pixels(super::style::TEXT_SIZE as f32),
                Some("tiny-skia"),
            )
            .await
            .ok_or("failed to create tiny-skia headless renderer for zh draft snapshot")?;

            let mut zh_workbench = Workbench::default();
            let sync_task = zh_workbench.sync(&zh_backend);
            drain_workbench_tasks(&mut zh_workbench, sync_task, &zh_backend, &mut zh_settings)
                .await;
            click_text_in_workbench(
                &zh_renderer,
                &mut zh_workbench,
                &zh_backend,
                &mut zh_settings,
                viewport,
                "新会话",
            )
            .await;

            zh_settings.sync_theme(&zh_backend.workspace.themes);
            let theme = zh_settings.app_theme.theme();
            let cs = zh_settings.app_theme.colors();
            let view = zh_workbench.view(&zh_backend, &zh_settings, viewport, false);
            render_and_save(
                &mut zh_renderer,
                view,
                &theme,
                cs.sidebar,
                cs.text,
                &out_dir.join("light_draft_zh.png"),
            )?;
        }

        Ok(())
    }
}
