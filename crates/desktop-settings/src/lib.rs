use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
};

use ice::{
    config::ConfigFile,
    environment::{BackgroundProfile, Preferences as EnvironmentPreferences, WritingStyleMode},
    orchestration::{ModelSelection, Project, ThreadMutation},
};
use ice_ui::Element;
use ice_ui::{breadcrumb::breadcrumb, input::input, select::select};
use ice_ui::{snooze, usage};
use iced::{
    Center, Color, Fill, Padding, Size, Task,
    widget::{Space, column, container, row, text, text_editor},
};
use serde::{Deserialize, Serialize};
use shadcn_iced::{
    button::Size as ButtonSize,
    icon::lucide,
    kbd::kbd,
    primitive::{
        Layer, Pressable,
        layer::{Animation, auto_focus},
    },
    switch::switch,
};
use uuid::Uuid;

use ice_desktop_i18n::{self as i18n, Language, Locale, updates::Channel};
use ice_desktop_platform::{notifications, updates};
use ice_desktop_syntax as syntax;
use ice_ui::{
    brand,
    motion::{self, Presence, SpringParams},
    panels::SavedPanel,
    scrolling,
    style::{self, ButtonStyle, Colors, Radius, ShadowLevel},
};
use keybindings::KeyPress;

pub struct Context<'a> {
    pub workspace: &'a ice::orchestration::Workspace,
    pub providers: Option<&'a ice::provider::ProviderCatalogs>,
    pub environment: Option<&'a ice::environment::EnvironmentIdentity>,
    pub userdata: Option<&'a Path>,
    pub sharing: Option<sharing::Info<'a>>,
    pub sharing_error: Option<&'a String>,
    pub clients: &'a [ice::sharing::Client],
}

pub mod appearance;
pub mod background;
mod cli;
pub mod keybindings;

#[cfg(target_os = "windows")]
pub fn cleanup_cli_on_uninstall(userdata: &Path) {
    cli::uninstall_for_userdata(userdata);
}
mod languages;
mod models;
mod navigation;
mod panels;
pub mod providers;
pub mod scheduled;
pub mod sharing;
pub mod threads;
pub mod typography;

pub use ice_desktop_client::preferences::*;
use ice_ui::style::{scaled, text_sm, text_xs, ui_font_medium, ui_font_semibold, ui_text};

// Settings dimensions and labels share the selected interface root size.
// Iced applies the window DPI once, after layout.
fn rem(units: f32) -> f32 {
    style::text_base() * units
}

fn dialog_size(viewport: Size, inset: f32, scale: f32) -> Size {
    // Snap the two equal margins, not the font metrics. This keeps both edges
    // of a centered dialog on physical pixels, even for an odd-sized window.
    let fit = |available: f32, maximum: f32| {
        let margin = inset.max((available - maximum) * 0.5);
        let margin = (margin * scale).ceil() / scale;
        (available - 2.0 * margin).max(1.0)
    };
    Size::new(
        fit(viewport.width, rem(80.0)),
        fit(viewport.height, rem(60.0)),
    )
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    General,
    Appearance,
    Chat,
    Diffs,
    Keybindings,
    Voice,
    Snapshots,
    Providers,
    Threads,
    Browser,
    Devices,
    ScheduledTasks,
    Projects,
    Languages,
    SourceControl,
    Worktrees,
    Environments,
    Access,
    Advanced,
    Maintenance,
    Labs,
    About,
    Licenses,
    Archive,
}

impl Page {
    fn name(self) -> &'static str {
        self.name_in(i18n::current())
    }

    pub const fn name_in(self, locale: Locale) -> &'static str {
        let t = locale.settings();
        match self {
            Self::General => t.page_general,
            Self::Appearance => t.page_appearance,
            Self::Chat => t.page_chat,
            Self::Diffs => t.page_diffs,
            Self::Keybindings => t.page_keybindings,
            Self::Voice => t.page_voice,
            Self::Snapshots => t.page_snapshots,
            Self::Providers => t.page_providers,
            Self::Threads => t.page_threads,
            Self::Browser => t.page_browser,
            Self::Devices => t.page_devices,
            Self::ScheduledTasks => t.page_scheduled_tasks,
            Self::Projects => t.page_projects,
            Self::Languages => t.page_languages,
            Self::SourceControl => t.page_source_control,
            Self::Worktrees => t.page_worktrees,
            Self::Environments => t.page_environments,
            Self::Access => t.page_access,
            Self::Advanced => t.page_advanced,
            Self::Maintenance => t.page_maintenance,
            Self::Labs => t.page_labs,
            Self::About => t.page_about,
            Self::Licenses => t.page_licenses,
            Self::Archive => t.page_archive,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Message {
    Sharing(sharing::Message),
    CliCommand(cli::Message),
    DesktopUpdate(updates::Command),
    UpdateChannel(Channel),
    OpenReleaseNotes,
    Page(Page),
    Search(String),
    RecordBinding(Option<&'static str>),
    ChangeBinding(&'static str, Option<String>),
    ResetBindings,
    SubmitSearch,
    Reveal(Page, &'static str),
    SelectProject(Box<Project>),
    OpenThread(String),
    OpenPath(PathBuf),
    ArchiveQuery(String),
    RestoreThread(String),
    DeleteThread(String),
    CancelDelete,
    ConfirmDelete,
    EnableTask(Uuid, bool),
    RunTask(Uuid),
    ChooseWorktreeDirectory,
    WorktreeDirectoryChosen(Result<Option<PathBuf>, String>),
    Scheduled(scheduled::Message),
    OperationFinished(Result<(), String>),
    Environment(EnvironmentChange),
    EditWriting(String),
    Writing(text_editor::Action),
    SaveWriting,
    CancelWriting,
    DiffLayout(DiffLayout),
    PullRequestsInApp(bool),
    ShowDetails(bool),
    Animations(bool),
    RenderEngine(RenderEngine),
    LogLevel(ice::logging::LogLevel),
    MemoryDiagnostics(bool),
    DisplayLanguage(Language),
    InAppNotifications(bool),
    NotificationMode(notifications::Mode),
    ShowTimestamps(bool),
    SlashSkills(bool),
    TimeFormat(TimeFormat),
    GroupThreads(bool),
    ProjectOrder(ProjectOrder),
    WorkingSection(bool),
    ConfirmUnpin(bool),
    ConfirmArchive(bool),
    ConfirmDeleteEnabled(bool),
    AutoSettleThreads(bool),
    SendShortcut(SendShortcut),
    FollowUpBehavior(FollowUpBehavior),
    ChatWidth(ChatWidth),
    Background(background::Message),
    Theme(appearance::Message),
    UiFont(typography::TextFont),
    UiFontSize(u8),
    ChatFont(typography::TextFont),
    ChatFontSize(u8),
    InputFont(typography::TextFont),
    InputFontSize(u8),
    TerminalFont(Option<String>),
    WrapCode(bool),
    RenderMath(bool),
    ThreadScope(Option<String>),
    ThreadDefaults(threads::Change),
    TitleModel(Option<String>),
    ReviewGuides(bool),
    RestoreDefaults,
    RefreshProviders,
    Language(languages::Message),
    Provider(providers::Message),
    ProjectName(String),
    SaveProjectName,
    ProjectNameSaved {
        request: Uuid,
        result: Result<String, String>,
    },
    ChooseDefaultProjectsDir,
    DefaultProjectsDirChosen(Result<Option<PathBuf>, String>),
    ResetDefaultProjectsDir,
    Close,
    Dismiss,
}

pub enum Action {
    Sharing(sharing::Message),
    DesktopUpdate(updates::Command),
    UpdateChannel(Channel),
    None,
    Task(Task<Message>),
    OpenThread(String),
    OpenPath(PathBuf),
    MutateThread(String, ThreadMutation),
    EnableTask(Uuid, bool),
    RunTask(Uuid),
    SaveTask(
        Option<Uuid>,
        Uuid,
        Box<ice::orchestration::ScheduledTaskSettings>,
    ),
    DeleteTask(Uuid),
    Theme(appearance::Change),
    SaveTheme(String, Box<ice::environment::ThemeFile>),
    ThreadDefaults(threads::Change),
    Environment(EnvironmentChange),
    RefreshProviders,
    LanguageChanged(&'static str),
    Antigravity(providers::antigravity::Request),
    ConfigureProvider(providers::Change, Option<uuid::Uuid>),
    ReviewGuides(bool),
    RenameProject {
        id: String,
        title: String,
        request: Uuid,
    },
}

#[derive(Clone, Debug)]
pub enum EnvironmentChange {
    StartWorktreeFromRemote(bool),
    WorktreeDirectory(Option<PathBuf>),
    ProviderUpdateChecks(bool),
    IncludeOtherProviderUsage(bool),
    IdleCompaction(ice::provider::claude::IdleCompaction),
    BackgroundProfile(BackgroundProfile),
    WritingStyle(WritingStyleMode),
    WritingInstructions(String),
    FollowTemplates(bool),
}

impl EnvironmentChange {
    pub fn apply(self, preferences: &mut EnvironmentPreferences) {
        match self {
            Self::StartWorktreeFromRemote(value) => {
                preferences.new_worktrees_start_from_origin = value
            }
            Self::WorktreeDirectory(path) => preferences.worktree_directory = path,
            Self::ProviderUpdateChecks(value) => preferences.enable_provider_update_checks = value,
            Self::IdleCompaction(value) => preferences.idle_compaction = value,
            Self::IncludeOtherProviderUsage(value) => {
                preferences.include_other_provider_usage = value
            }
            Self::BackgroundProfile(profile) => preferences.background_activity.profile = profile,
            Self::WritingStyle(mode) => preferences.source_control_writing_style.mode = mode,
            Self::WritingInstructions(instructions) => {
                preferences.source_control_writing_style.custom_instructions = instructions;
            }
            Self::FollowTemplates(enabled) => {
                preferences
                    .source_control_writing_style
                    .follow_change_request_templates = enabled;
            }
        }
    }
}

pub struct Settings {
    pub sharing: sharing::State,
    cli_command: cli::State,
    pub desktop_updates: updates::Status,
    pub preferences: Preferences,
    pub system_theme: iced::theme::Mode,
    /// All workbenches share this device's resolved palette, including WSL and remote sessions.
    pub app_theme: style::AppTheme,
    pub window_scale_factor: f32,
    system_locale: Locale,
    pub favorite_models: Vec<ModelSelection>,
    pub title_model: Option<String>,
    pub default_projects_dir: Option<String>,
    terminal_font: Option<String>,
    pub keybindings: keybindings::Keybindings,
    state: SavedState,
    page: Page,
    query: String,
    archive_query: String,
    recording_binding: Option<&'static str>,
    delete_thread: Option<String>,
    provider_editor: providers::Editor,
    languages: languages::State,
    scheduled: scheduled::State,
    theme_editor: appearance::Editor,
    background: background::State,
    thread_scope: Option<String>,
    writing_draft: Option<text_editor::Content>,
    presence: Presence,
    project: Option<ProjectSettings>,
    config: ConfigFile,
    state_file: PathBuf,
    error: Option<String>,
}

struct ProjectSettings {
    id: String,
    workspace: PathBuf,
    saved_name: String,
    name: String,
    saving: Option<Uuid>,
    error: Option<String>,
}

impl ProjectSettings {
    fn can_save(&self) -> bool {
        let name = self.name.trim();
        self.saving.is_none() && !name.is_empty() && name != self.saved_name
    }
}

const DIALOG_RADIUS: f32 = Radius::XL;
const TYPOGRAPHY_SCALE_VERSION: u8 = 2;

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct DeviceSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    update_channel: Option<Channel>,
    #[serde(default)]
    typography_scale_version: u8,
    #[serde(flatten)]
    preferences: Preferences,
    favorite_models: Vec<ModelSelection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    title_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    default_projects_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    terminal_font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chat_background: Option<background::Config>,
    keybindings: keybindings::Keybindings,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct SavedState {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pinned_environments: Vec<Uuid>,
    #[cfg(windows)]
    wsl: sharing::wsl::Target,
    right_panel_tabs: Vec<SavedPanel>,
    usage: usage::Preferences,
    #[serde(skip_serializing_if = "Option::is_none")]
    window: Option<ice_ui::window::WindowState>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct LegacySettings {
    #[serde(flatten)]
    device: DeviceSettings,
    #[serde(flatten)]
    state: SavedState,
}

#[derive(Clone, PartialEq, Eq)]
struct TitleModelOption {
    slug: Option<String>,
    label: String,
}

impl std::fmt::Display for TitleModelOption {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.label)
    }
}

impl Settings {
    pub fn sync_theme(&mut self, local: &ice::environment::ThemePreferences) {
        self.app_theme
            .sync(self.preferences.appearance, local, self.system_theme);
    }

    #[cfg(windows)]
    pub fn start_wsl(&mut self) -> Task<Message> {
        self.sharing.start_wsl(self.state.wsl.clone())
    }

    pub fn refresh_cli_command(&self) -> Task<Message> {
        self.cli_command.refresh()
    }
    pub fn is_open(&self) -> bool {
        self.presence.is_open()
    }

    pub fn showing_access(&self) -> bool {
        self.is_mounted() && self.page == Page::Access
    }

    pub fn is_mounted(&self) -> bool {
        self.presence.is_mounted()
    }

    pub fn is_animating(&self) -> bool {
        self.presence.is_animating() || self.sharing.is_animating()
    }

    pub fn advance_motion(&mut self, dt: f32) {
        self.presence.step(dt);
        self.sharing.advance_motion(dt);
    }

    pub fn show(&mut self, project: Option<&Project>) {
        self.presence.show();
        self.query.clear();
        self.delete_thread = None;
        self.recording_binding = None;
        self.select_project(project);
        if self.project.is_some() {
            self.set_page(Page::Projects);
        }
    }

    fn set_page(&mut self, page: Page) {
        if page != Page::Environments {
            self.provider_editor.ssh = Default::default();
        }
        self.page = page;
    }

    fn select_project(&mut self, project: Option<&Project>) {
        self.project = project.map(|project| ProjectSettings {
            id: project.id.clone(),
            workspace: project.root.clone(),
            saved_name: project.title.clone(),
            name: project.title.clone(),
            saving: None,
            error: None,
        });
    }

    pub fn set_error(&mut self, error: String) {
        self.error = Some(error);
    }

    pub fn key_press(&mut self, press: &KeyPress) -> Action {
        use iced::keyboard::{Key, key::Named};
        if press.repeat {
            return Action::None;
        }
        if let Some(command) = self.recording_binding {
            let Some(chord) = keybindings::chord(&press.key, press.modifiers) else {
                return Action::None;
            };
            return self.update(Message::ChangeBinding(command, Some(chord)));
        }
        let find = press.modifiers.command()
            && !press.modifiers.alt()
            && !press.modifiers.shift()
            && press.key.as_ref() == Key::Character("f");
        let slash = !press.captured
            && press.modifiers.is_empty()
            && press.key.as_ref() == Key::Character("/");
        if find || slash {
            return Action::Task(iced::widget::operation::focus(navigation::SEARCH));
        }
        if !press.captured && press.key.as_ref() == Key::Named(Named::Escape) {
            return self.dismiss();
        }
        Action::None
    }

    pub fn dismiss(&mut self) -> Action {
        if self.page == Page::Environments && self.provider_editor.ssh.dismiss_prompt() {
            return Action::None;
        }
        if self.page == Page::Access && self.sharing.dismiss() {
            return Action::None;
        }
        if self.recording_binding.is_some() {
            return self.update(Message::RecordBinding(None));
        }
        if self.delete_thread.is_some() {
            return self.update(Message::CancelDelete);
        }
        if self.page == Page::ScheduledTasks && self.scheduled.dismiss() {
            return self.update(Message::Scheduled(scheduled::Message::Close));
        }
        if self.page == Page::Appearance && self.theme_editor.is_open() {
            return self.update(Message::Theme(appearance::Message::Close));
        }
        if self.page == Page::Providers && self.provider_editor.dismiss() {
            return Action::None;
        }
        if !self.query.is_empty() {
            return self.update(Message::Search(String::new()));
        }
        self.update(Message::Close)
    }

    pub fn load(userdata: &Path, config: ConfigFile, default_channel: Channel) -> Self {
        Self::load_with_locale(
            userdata,
            config,
            i18n::detect_system_locale(),
            default_channel,
        )
    }

    fn load_with_locale(
        userdata: &Path,
        config: ConfigFile,
        system_locale: Locale,
        default_channel: Channel,
    ) -> Self {
        let state_file = userdata.join("desktop-state.json");
        let mut error = None;
        let mut device = config.read_section("desktop").unwrap_or_else(|cause| {
            error = Some(format!(
                "Could not read {}: {cause}",
                config.path().display()
            ));
            None
        });
        let state = read_json(&state_file).unwrap_or_else(|cause| {
            error.get_or_insert_with(|| format!("Could not read desktop state: {cause}"));
            None
        });
        let legacy = if device.is_none() || state.is_none() {
            read_json::<LegacySettings>(&userdata.join("desktop-settings.json"))
                .unwrap_or_else(|cause| {
                    error.get_or_insert_with(|| {
                        format!("Could not import desktop settings: {cause}")
                    });
                    None
                })
                .unwrap_or_default()
        } else {
            LegacySettings::default()
        };
        if device.is_none() && error.is_none() {
            let mut initial = legacy.device.clone();
            initial.typography_scale_version = TYPOGRAPHY_SCALE_VERSION;
            device = config
                .update_section("desktop", initial, |_| Ok(()))
                .map(|(device, ())| Some(device))
                .unwrap_or_else(|cause| {
                    error = Some(format!(
                        "Could not write {}: {cause}",
                        config.path().display()
                    ));
                    None
                });
        }
        let mut saved = device.unwrap_or(legacy.device);
        // Migrate untouched legacy V1 typography defaults (10px/11px) once to V2 (14px/14px)
        // while preserving any explicit user-chosen font sizes.
        if saved.typography_scale_version < TYPOGRAPHY_SCALE_VERSION {
            if saved.preferences.typography.chat_size == 10
                && saved.preferences.typography.input_size == 11
            {
                saved.preferences.typography.chat_size = typography::Typography::DEFAULTS.chat_size;
                saved.preferences.typography.input_size =
                    typography::Typography::DEFAULTS.input_size;
            }
            saved.typography_scale_version = TYPOGRAPHY_SCALE_VERSION;
            if error.is_none() {
                let _ = config.update_section("desktop", saved.clone(), |stored| {
                    *stored = saved.clone();
                    Ok(())
                });
            }
        }
        let settings = Self {
            desktop_updates: updates::Status::disabled(
                saved.update_channel.unwrap_or(default_channel),
            ),
            preferences: saved.preferences,
            system_theme: iced::theme::Mode::None,
            app_theme: style::AppTheme::new(
                saved.preferences.appearance,
                &Default::default(),
                iced::theme::Mode::None,
            ),
            window_scale_factor: 1.0,
            system_locale,
            favorite_models: saved.favorite_models,
            title_model: saved.title_model,
            default_projects_dir: saved.default_projects_dir,
            terminal_font: saved.terminal_font,
            keybindings: saved.keybindings,
            state: state.unwrap_or(legacy.state),
            page: Page::General,
            query: String::new(),
            archive_query: String::new(),
            recording_binding: None,
            delete_thread: None,
            provider_editor: providers::Editor::default(),
            languages: languages::State::load(userdata),
            sharing: sharing::State::default(),
            cli_command: cli::State::new(userdata),
            scheduled: scheduled::State::default(),
            theme_editor: appearance::Editor::default(),
            background: background::State::new(userdata, saved.chat_background),
            thread_scope: None,
            writing_draft: None,
            presence: Presence::closed(SpringParams::GENTLE),
            project: None,
            config,
            state_file,
            error,
        };
        i18n::set_active_locale(settings.locale());
        settings.preferences.typography.apply_ui();
        motion::set_enabled(settings.preferences.animations);
        settings
    }

    pub fn locale(&self) -> Locale {
        self.preferences.language.resolve(self.system_locale)
    }

    pub fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn load_for_test(userdata: &Path) -> Self {
        motion::settle_for_test();
        i18n::isolate_locale_for_test();
        Self::load_with_locale(
            userdata,
            ConfigFile::new(userdata.join("config.toml")),
            Locale::En,
            Channel::Nightly,
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn toggle_favorite(&mut self, model: ModelSelection) -> io::Result<()> {
        self.edit_device(|device| {
            let favorites = &mut device.favorite_models;
            if let Some(index) = favorites.iter().position(|favorite| favorite == &model) {
                favorites.remove(index);
            } else {
                favorites.push(model);
            }
        })
    }

    pub fn right_panel_tabs(&self) -> Vec<SavedPanel> {
        self.state.right_panel_tabs.clone()
    }

    pub fn usage_preferences(&self) -> &usage::Preferences {
        &self.state.usage
    }

    pub fn usage_config(&self) -> ConfigFile {
        self.config.clone()
    }

    pub fn save_usage_preferences(&mut self, preferences: &usage::Preferences) {
        if &self.state.usage != preferences {
            let mut state = self.state.clone();
            state.usage = preferences.clone();
            if let Err(error) = self.save_state(state) {
                self.set_error(format!("Could not save usage preferences: {error}"));
            }
        }
    }

    pub fn saved_window(&self) -> Option<ice_ui::window::WindowState> {
        self.state.window
    }

    pub fn save_window(&mut self, window: ice_ui::window::WindowState) -> io::Result<()> {
        if self.state.window != Some(window) {
            let mut state = self.state.clone();
            state.window = Some(window);
            self.save_state(state)?;
        }
        Ok(())
    }

    pub fn save_right_panel_tabs(&mut self, tabs: Vec<SavedPanel>) -> io::Result<()> {
        if self.state.right_panel_tabs != tabs {
            let mut state = self.state.clone();
            state.right_panel_tabs = tabs;
            self.save_state(state)?;
        }
        Ok(())
    }

    pub fn pinned_environments(&self) -> &[Uuid] {
        &self.state.pinned_environments
    }

    pub fn toggle_environment_pin(&mut self, id: Uuid) -> io::Result<()> {
        let mut state = self.state.clone();
        if state.pinned_environments.contains(&id) {
            state.pinned_environments.retain(|key| *key != id);
        } else {
            state.pinned_environments.insert(0, id);
        }
        self.save_state(state)
    }

    pub fn update(&mut self, message: Message) -> Action {
        match message {
            #[cfg(windows)]
            Message::Sharing(sharing::Message::Wsl(target)) => {
                if target == self.state.wsl {
                    return Action::None;
                }
                let mut saved = self.state.clone();
                saved.wsl = target.clone();
                if let Err(e) = self.save_state(saved) {
                    self.set_error(e.to_string());
                    return Action::None;
                }
                self.detach_wsl();
                Action::Sharing(sharing::Message::Wsl(target))
            }
            Message::Sharing(message) => Action::Sharing(message),
            Message::CliCommand(message) => self.update_cli_command(message),
            Message::DesktopUpdate(command) => Action::DesktopUpdate(command),
            Message::UpdateChannel(channel) => {
                if !self.desktop_updates.can_change_channel()
                    || channel == self.desktop_updates.channel()
                {
                    return Action::None;
                }
                if let Err(error) = self.edit_device(|device| device.update_channel = Some(channel))
                {
                    self.set_error(format!(
                        "Could not save the desktop update channel: {error}"
                    ));
                    return Action::None;
                }
                Action::UpdateChannel(channel)
            }
            Message::OpenReleaseNotes => {
                if let Some(url) = self.desktop_updates.notes_url()
                    && let Err(error) = open::that_detached(url)
                {
                    self.set_error(format!("Could not open the release notes: {error}"));
                }
                Action::None
            }
            Message::Dismiss => self.dismiss(),
            Message::Close => {
                self.provider_editor.ssh = Default::default();
                self.presence.hide();
                self.sharing.hide_share();
                self.delete_thread = None;
                self.recording_binding = None;
                self.provider_editor.clear_held_models();
                Action::None
            }
            Message::RefreshProviders => Action::RefreshProviders,
            Message::Language(message) => self.update_language(message),
            Message::Provider(message) => self.update_provider(message),
            Message::ReviewGuides(enabled) => Action::ReviewGuides(enabled),
            Message::Page(page) => {
                if page != Page::Access {
                    self.sharing.hide_share();
                }
                self.set_page(page);
                self.query.clear();
                self.delete_thread = None;
                self.recording_binding = None;
                let scroll = navigation::scroll_to_top();
                if page == Page::About {
                    Action::Task(Task::batch([scroll, self.cli_command.refresh()]))
                } else {
                    Action::Task(scroll)
                }
            }
            Message::Search(query) => {
                self.query = query;
                Action::None
            }
            Message::RecordBinding(command) => {
                self.recording_binding = command;
                Action::None
            }
            Message::ChangeBinding(command, value) => {
                if let Some(chord) = &value
                    && !chord.is_empty()
                    && let Some(existing) = self.keybindings.conflict(command, chord)
                {
                    self.set_error(i18n::current().keybinding_conflict(chord, existing));
                    return Action::None;
                }
                self.recording_binding = None;
                self.change(|device| {
                    if let Some(value) = value {
                        device.keybindings.0.insert(command.to_owned(), value);
                    } else {
                        device.keybindings.0.remove(command);
                    }
                })
            }
            Message::ResetBindings => {
                self.recording_binding = None;
                self.change(|device| device.keybindings.0.clear())
            }
            Message::SubmitSearch => {
                if let Some(result) = navigation::search(&self.query).next() {
                    self.set_page(result.page);
                    self.query.clear();
                    let reveal = navigation::reveal(result.key);
                    if result.page == Page::About {
                        Action::Task(Task::batch([reveal, self.cli_command.refresh()]))
                    } else {
                        Action::Task(reveal)
                    }
                } else {
                    Action::None
                }
            }
            Message::Reveal(page, key) => {
                self.set_page(page);
                self.query.clear();
                let reveal = navigation::reveal(key);
                if page == Page::About {
                    Action::Task(Task::batch([reveal, self.cli_command.refresh()]))
                } else {
                    Action::Task(reveal)
                }
            }
            Message::SelectProject(project) => {
                self.select_project(Some(&project));
                Action::None
            }
            Message::OpenThread(thread) => {
                self.presence.hide();
                Action::OpenThread(thread)
            }
            Message::OpenPath(path) => Action::OpenPath(path),
            Message::ArchiveQuery(query) => {
                self.archive_query = query;
                self.delete_thread = None;
                Action::None
            }
            Message::RestoreThread(thread) => {
                Action::MutateThread(thread, ThreadMutation::Archive(false))
            }
            Message::DeleteThread(thread) => {
                if !self.preferences.confirm_delete {
                    return Action::MutateThread(thread, ThreadMutation::Delete);
                }
                self.delete_thread = Some(thread);
                Action::None
            }
            Message::CancelDelete => {
                self.delete_thread = None;
                Action::None
            }
            Message::ConfirmDelete => self.delete_thread.take().map_or(Action::None, |thread| {
                Action::MutateThread(thread, ThreadMutation::Delete)
            }),
            Message::EnableTask(id, enabled) => Action::EnableTask(id, enabled),
            Message::RunTask(id) => Action::RunTask(id),
            Message::ChooseWorktreeDirectory => {
                let title = i18n::settings().worktree_location_title;
                Action::Task(Task::perform(
                    ice_desktop_platform::blocking(move || {
                        Ok(rfd::FileDialog::new().set_title(title).pick_folder())
                    }),
                    Message::WorktreeDirectoryChosen,
                ))
            }
            Message::WorktreeDirectoryChosen(Ok(Some(path))) => {
                Action::Environment(EnvironmentChange::WorktreeDirectory(Some(path)))
            }
            Message::WorktreeDirectoryChosen(Ok(None)) => Action::None,
            Message::WorktreeDirectoryChosen(Err(error)) => {
                self.set_error(error);
                Action::None
            }
            Message::ChooseDefaultProjectsDir => {
                let title = i18n::settings().default_projects_dir_title;
                let initial = self
                    .default_projects_dir
                    .as_deref()
                    .and_then(|value| ice::runtime::resolve_path(Path::new(value)).ok())
                    .filter(|path| path.is_dir());
                Action::Task(Task::perform(
                    ice_desktop_platform::blocking(move || {
                        let mut dialog = rfd::FileDialog::new().set_title(title);
                        if let Some(dir) = initial {
                            dialog = dialog.set_directory(dir);
                        }
                        Ok(dialog.pick_folder())
                    }),
                    Message::DefaultProjectsDirChosen,
                ))
            }
            Message::DefaultProjectsDirChosen(Ok(Some(path))) => {
                let next = path.to_string_lossy().into_owned();
                self.change(move |device| {
                    device.default_projects_dir = Some(next);
                })
            }
            Message::DefaultProjectsDirChosen(Ok(None)) => Action::None,
            Message::DefaultProjectsDirChosen(Err(error)) => {
                self.set_error(error);
                Action::None
            }
            Message::ResetDefaultProjectsDir => self.change(|device| {
                device.default_projects_dir = None;
            }),
            Message::Scheduled(message) => match self.scheduled.update(message) {
                Ok(action) => action,
                Err(error) => {
                    self.set_error(error);
                    Action::None
                }
            },
            Message::Environment(change) => Action::Environment(change),
            Message::EditWriting(value) => {
                self.writing_draft = Some(text_editor::Content::with_text(&value));
                Action::None
            }
            Message::Writing(action) => {
                if let Some(draft) = &mut self.writing_draft {
                    draft.perform(action);
                }
                Action::None
            }
            Message::SaveWriting => self.writing_draft.as_ref().map_or(Action::None, |draft| {
                Action::Environment(EnvironmentChange::WritingInstructions(
                    draft.text().trim().to_owned(),
                ))
            }),
            Message::CancelWriting => {
                self.writing_draft = None;
                Action::None
            }
            Message::ThreadScope(scope) => {
                self.thread_scope = scope;
                Action::None
            }
            Message::ThreadDefaults(change) => Action::ThreadDefaults(change),
            Message::OperationFinished(result) => {
                if let Err(error) = result {
                    self.set_error(error);
                }
                Action::None
            }
            Message::ProjectName(name) => {
                if let Some(project) = &mut self.project {
                    project.name = name;
                    project.error = None;
                }
                Action::None
            }
            Message::SaveProjectName => {
                if let Some(project) = &mut self.project
                    && project.can_save()
                {
                    let request = Uuid::new_v4();
                    project.saving = Some(request);
                    return Action::RenameProject {
                        id: project.id.clone(),
                        title: project.name.trim().to_owned(),
                        request,
                    };
                }
                Action::None
            }
            Message::ProjectNameSaved { request, result } => {
                if let Some(project) = &mut self.project
                    && project.saving == Some(request)
                {
                    project.saving = None;
                    match result {
                        Ok(name) => {
                            project.saved_name = name.clone();
                            project.name = name;
                        }
                        Err(error) => project.error = Some(error),
                    }
                }
                Action::None
            }
            Message::ShowDetails(show) => {
                self.change(|device| device.preferences.show_details = show)
            }
            Message::Animations(enabled) => {
                self.change(|device| device.preferences.animations = enabled)
            }
            Message::RenderEngine(engine) => {
                self.change(|device| device.preferences.render_engine = engine)
            }
            Message::LogLevel(level) => self.change(|device| device.preferences.log_level = level),
            Message::MemoryDiagnostics(enabled) => {
                self.change(|device| device.preferences.memory_diagnostics = enabled)
            }
            Message::DisplayLanguage(language) => {
                self.change(|device| device.preferences.language = language)
            }
            Message::InAppNotifications(enabled) => {
                self.change(|device| device.preferences.in_app_notifications = enabled)
            }
            Message::NotificationMode(mode) => {
                self.change(|device| device.preferences.notification_mode = mode)
            }
            Message::SlashSkills(show) => {
                self.change(|device| device.preferences.show_skills_in_slash_menu = show)
            }
            Message::ShowTimestamps(show) => {
                self.change(|device| device.preferences.show_timestamps = show)
            }
            Message::TimeFormat(format) => {
                self.change(|device| device.preferences.time_format = format)
            }
            Message::GroupThreads(grouped) => {
                self.change(|device| device.preferences.group_threads = grouped)
            }
            Message::ProjectOrder(order) => {
                self.change(|device| device.preferences.project_order = order)
            }
            Message::WorkingSection(show) => {
                self.change(|device| device.preferences.working_section = show)
            }
            Message::ConfirmUnpin(enabled) => {
                self.change(|device| device.preferences.confirm_unpin = enabled)
            }
            Message::ConfirmArchive(enabled) => {
                self.change(|device| device.preferences.confirm_archive = enabled)
            }
            Message::ConfirmDeleteEnabled(enabled) => {
                self.change(|device| device.preferences.confirm_delete = enabled)
            }
            Message::AutoSettleThreads(enabled) => {
                self.change(|device| device.preferences.auto_settle_threads = enabled)
            }
            Message::FollowUpBehavior(behavior) => {
                self.change(|device| device.preferences.follow_up_behavior = behavior)
            }
            Message::SendShortcut(shortcut) => {
                self.change(|device| device.preferences.send_shortcut = shortcut)
            }
            Message::ChatWidth(width) => {
                self.change(|device| device.preferences.chat_width = width)
            }
            Message::Background(message) => self.update_background(message),
            Message::DiffLayout(layout) => {
                self.change(|device| device.preferences.diff_layout = layout)
            }
            Message::PullRequestsInApp(enabled) => {
                self.change(|device| device.preferences.pull_requests_in_app = enabled)
            }
            Message::Theme(message) => match self.theme_editor.update(message) {
                Ok(action) => action,
                Err(error) => {
                    self.set_error(error);
                    Action::None
                }
            },
            Message::UiFont(font) => {
                self.change(|device| device.preferences.typography.ui_font = font)
            }
            Message::UiFontSize(size) => {
                self.change(|device| device.preferences.typography.ui_size = size)
            }
            Message::ChatFont(font) => {
                self.change(|device| device.preferences.typography.chat_font = font)
            }
            Message::ChatFontSize(size) => {
                self.change(|device| device.preferences.typography.chat_size = size)
            }
            Message::InputFont(font) => {
                self.change(|device| device.preferences.typography.input_font = font)
            }
            Message::InputFontSize(size) => {
                self.change(|device| device.preferences.typography.input_size = size)
            }
            Message::TerminalFont(font) => self.change(|device| device.terminal_font = font),
            Message::WrapCode(wrap) => {
                self.change(|device| device.preferences.typography.wrap_code = wrap)
            }
            Message::RenderMath(enabled) => {
                self.change(|device| device.preferences.typography.render_math = enabled)
            }
            Message::TitleModel(model) => self.change(|device| device.title_model = model),
            Message::RestoreDefaults => {
                self.background.cancel_import();
                self.change(|device| {
                    device.preferences = Preferences::DEFAULTS;
                    device.title_model = None;
                    device.keybindings.0.clear();
                    device.default_projects_dir = None;
                    device.terminal_font = None;
                    device.chat_background = None;
                })
            }
        }
    }

    fn change(&mut self, edit: impl FnOnce(&mut DeviceSettings)) -> Action {
        if let Err(error) = self.edit_device(edit) {
            self.set_error(format!("Could not save desktop settings: {error}"));
        }
        Action::None
    }

    fn edit_device(&mut self, edit: impl FnOnce(&mut DeviceSettings)) -> io::Result<()> {
        let initial = DeviceSettings {
            update_channel: Some(self.desktop_updates.channel()),
            typography_scale_version: TYPOGRAPHY_SCALE_VERSION,
            preferences: self.preferences,
            favorite_models: self.favorite_models.clone(),
            title_model: self.title_model.clone(),
            keybindings: self.keybindings.clone(),
            default_projects_dir: self.default_projects_dir.clone(),
            terminal_font: self.terminal_font.clone(),
            chat_background: self.background.saved,
        };
        let (device, ()) = self.config.update_section("desktop", initial, |device| {
            device.typography_scale_version = TYPOGRAPHY_SCALE_VERSION;
            edit(device);
            Ok(())
        })?;
        let previous_level = self.preferences.log_level;
        self.preferences = device.preferences;
        self.favorite_models = device.favorite_models;
        self.title_model = device.title_model;
        self.keybindings = device.keybindings;
        self.default_projects_dir = device.default_projects_dir;
        self.terminal_font = device.terminal_font;
        self.background.sync(device.chat_background);
        i18n::set_active_locale(self.locale());
        self.preferences.typography.apply_ui();
        motion::set_enabled(self.preferences.animations);
        if previous_level != self.preferences.log_level {
            ice::logging::set_desktop_level(self.preferences.log_level)?;
        }
        Ok(())
    }

    fn save_state(&mut self, state: SavedState) -> io::Result<()> {
        let directory = self.state_file.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a desktop state directory",
            )
        })?;
        std::fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer_pretty(file.as_file_mut(), &state)?;
        file.as_file().sync_all()?;
        file.persist(&self.state_file)
            .map_err(|error| error.error)?;
        self.state = state;
        Ok(())
    }

    pub fn overlay<'a, Parent: Clone + 'a>(
        &'a self,
        base: Element<'a, Parent>,
        viewport: Size,
        backend: &Context<'a>,
        cs: Colors,
        map: fn(Message) -> Parent,
    ) -> Element<'a, Parent> {
        let inset = if viewport.width.min(viewport.height) >= 820.0 {
            rem(2.5)
        } else {
            rem(1.5)
        };
        let progress = self.presence.progress();
        let mounted = self.presence.is_mounted();
        let open = self.presence.is_open();
        let panel: Element<'a, Message> = if mounted {
            let size = dialog_size(viewport, inset, self.window_scale_factor);
            let modal_cs = cs.with_alpha(motion::modal_opacity(progress, open));
            let card = container(self.view(backend, modal_cs, size, viewport.height))
                .id("settings-dialog")
                .width(size.width)
                .height(size.height)
                .padding(1)
                .clip(true)
                .style(move |_| iced::widget::container::Style {
                    background: Some(modal_cs.background.into()),
                    border: iced::border::rounded(DIALOG_RADIUS)
                        .color(modal_cs.border)
                        .width(1),
                    shadow: style::shadow_alpha(
                        ShadowLevel::Modal,
                        modal_cs.dark,
                        modal_cs.opacity,
                    ),
                    ..Default::default()
                });
            motion::modal_reveal(progress, open, card).into()
        } else {
            Space::new().into()
        };
        let dark = cs.dark;
        Layer::new(base, panel.map(map), mounted)
            .animation(Animation::None)
            .padding(inset)
            .backdrop_with(move |_| {
                Color::BLACK.scale_alpha(motion::backdrop_alpha(progress, dark))
            })
            .on_dismiss(map(Message::Dismiss))
            .into()
    }

    fn view<'a>(
        &'a self,
        backend: &Context<'a>,
        cs: Colors,
        size: Size,
        viewport_height: f32,
    ) -> Element<'a, Message> {
        let locale = self.locale();
        let t = locale.settings();
        let common = locale.common();
        let pt = locale.providers();
        let providers = backend.providers;
        let nav = navigation::sidebar(self.page, &self.query, cs);
        let content_area = size.width - 2.0 - navigation::sidebar_width();
        let horizontal_padding = if size.width >= rem(40.0) {
            rem(1.5)
        } else {
            rem(1.25)
        };
        let content_width = (content_area.min(rem(56.0)) - 2.0 * horizontal_padding).max(1.0);
        let header = row![
            breadcrumb()
                .item(ui_text(common.settings).size(text_sm()).color(cs.muted))
                .item(ui_text(self.page.name()).size(text_sm()).color(cs.text)),
            Space::new().width(Fill),
            if self.page == Page::General {
                style::control_with(
                    row![
                        lucide::ROTATE_CCW.sized(13),
                        ui_text(t.restore_device_defaults).size(text_xs())
                    ]
                    .spacing(6)
                    .align_y(Center),
                    ButtonStyle::Quiet,
                )
                .size(ButtonSize::Sm)
                .on_press_maybe(
                    (self.preferences != Preferences::DEFAULTS
                        || self.title_model.is_some()
                        || !self.keybindings.0.is_empty())
                    .then_some(Message::RestoreDefaults),
                )
                .into()
            } else if self.page == Page::Licenses {
                style::control(common.back, ButtonStyle::Quiet)
                    .icon(lucide::ARROW_LEFT)
                    .size(ButtonSize::Sm)
                    .on_press(Message::Page(Page::About))
                    .into()
            } else {
                Element::from(Space::new().width(0).height(0))
            },
            // Capture initial modal focus silently so opening Settings neither
            // steals keyboard shortcuts into the search box nor draws a focus
            // ring around the close button.
            auto_focus(
                Pressable::new(Space::new())
                    .width(1)
                    .height(1)
                    .focusable(true)
                    .style(|_, _| iced::widget::button::Style::default()),
            ),
            style::icon_button(
                lucide::X,
                t.close_settings,
                ButtonStyle::Quiet,
                Some(Message::Close),
            ),
        ]
        .spacing(9)
        .align_y(Center)
        .height(rem(3.0) - 1.0)
        .padding(Padding::ZERO.left(rem(1.25)).right(rem(0.5)));
        let mut body = column![].spacing(rem(1.5)).width(Fill);
        match self.page {
            Page::General => {
                body = body
                    .push(group(
                        t.notifications_group,
                        column![
                            setting_keyed(
                                "Thread notifications",
                                t.thread_notifications_title,
                                t.thread_notifications_desc,
                                select(
                                    Some(self.preferences.notification_mode),
                                    Message::NotificationMode
                                )
                                .options(notifications::Mode::ALL),
                            ),
                            separator(),
                            setting_keyed(
                                "In-app notifications",
                                t.in_app_notifications_title,
                                t.in_app_notifications_desc,
                                switch(self.preferences.in_app_notifications)
                                    .on_toggle(Message::InAppNotifications),
                            )
                        ],
                    ))
                    .push(group(
                        t.sidebar_group,
                        column![
                            setting_keyed(
                                "Project grouping",
                                t.project_grouping_title,
                                t.project_grouping_desc,
                                switch(self.preferences.group_threads)
                                    .on_toggle(Message::GroupThreads),
                            ),
                            separator(),
                            setting_keyed(
                                "Project order",
                                t.project_order_title,
                                t.project_order_desc,
                                select(Some(self.preferences.project_order), Message::ProjectOrder)
                                    .options([ProjectOrder::RecentActivity, ProjectOrder::Name]),
                            ),
                            separator(),
                            setting_keyed(
                                "Working section",
                                t.working_section_title,
                                t.working_section_desc,
                                switch(self.preferences.working_section)
                                    .on_toggle(Message::WorkingSection),
                            ),
                            separator(),
                            setting_keyed(
                                "User message timestamps",
                                t.user_timestamps_title,
                                t.user_timestamps_desc,
                                switch(self.preferences.show_timestamps)
                                    .on_toggle(Message::ShowTimestamps),
                            ),
                            separator(),
                            setting_keyed(
                                "Time format",
                                t.time_format_title,
                                t.time_format_desc,
                                select(Some(self.preferences.time_format), Message::TimeFormat)
                                    .options([TimeFormat::TwelveHour, TimeFormat::TwentyFourHour]),
                            ),
                        ],
                    ))
                    .push(group(
                        t.confirmations_group,
                        column![
                            setting_keyed(
                                "Unpin confirmation",
                                t.unpin_confirmation_title,
                                t.unpin_confirmation_desc,
                                switch(self.preferences.confirm_unpin)
                                    .on_toggle(Message::ConfirmUnpin)
                            ),
                            separator(),
                            setting_keyed(
                                "Archive confirmation",
                                t.archive_confirmation_title,
                                t.archive_confirmation_desc,
                                switch(self.preferences.confirm_archive)
                                    .on_toggle(Message::ConfirmArchive)
                            ),
                            separator(),
                            setting_keyed(
                                "Delete confirmation",
                                t.delete_confirmation_title,
                                t.delete_confirmation_desc,
                                switch(self.preferences.confirm_delete)
                                    .on_toggle(Message::ConfirmDeleteEnabled)
                            ),
                        ],
                    ));
            }
            Page::Keybindings => {
                body = body.push(keybindings::view(self));
                let shortcuts = [
                    (t.shortcut_usage_metrics, "C / T / L"),
                    (t.shortcut_usage_period, "Ctrl+Shift+1–4"),
                    (t.shortcut_select_model, "Ctrl+1–9"),
                    (
                        t.shortcut_send_prompt,
                        self.preferences.send_shortcut.key("First line"),
                    ),
                    (t.shortcut_new_line, "Shift+Enter"),
                ];
                let shortcuts = column(shortcuts.into_iter().map(|(label, key)| {
                    row![ui_text(label).size(scaled(14.0)).width(Fill), kbd(key)]
                        .align_y(Center)
                        .padding([8, 12])
                        .into()
                }))
                .spacing(1);
                body = body.push(group(t.context_shortcuts_group, shortcuts));
            }
            Page::Appearance => {
                let mut language_select =
                    select(Some(self.preferences.language), Message::DisplayLanguage);
                for option in Language::ALL {
                    language_select = language_select
                        .option(option, option.option_label(locale, self.system_locale));
                }
                body = body
                    .push(appearance::view(self, backend, cs))
                    .push(group(
                        t.interface_group,
                        column![
                            setting_keyed(
                                "Display language",
                                t.language_title,
                                t.language_description,
                                language_select,
                            ),
                            separator(),
                            setting_keyed(
                                "Chat width",
                                t.chat_width_title,
                                t.chat_width_desc,
                                select(Some(self.preferences.chat_width), Message::ChatWidth)
                                    .options([
                                        ChatWidth::Comfortable,
                                        ChatWidth::Wide,
                                        ChatWidth::Full
                                    ]),
                            ),
                            separator(),
                            setting_keyed(
                                "Thread details",
                                t.thread_details_title,
                                t.thread_details_desc,
                                switch(self.preferences.show_details)
                                    .on_toggle(Message::ShowDetails),
                            ),
                            separator(),
                            setting_keyed(
                                "Animations",
                                t.animations_title,
                                t.animations_desc,
                                switch(self.preferences.animations).on_toggle(Message::Animations),
                            ),
                        ],
                    ))
                    .push(typography::view(
                        self.preferences.typography,
                        self.terminal_font(),
                    ));
            }
            Page::Chat => {
                let behavior = self.preferences.follow_up_behavior;
                body = body
                    .push(group(
                        t.composer_group,
                        column![
                            providers::detail_row_keyed(
                                "Send shortcut",
                                t.send_shortcut_title,
                                Some(t.send_shortcut_desc.into()),
                                Some(
                                    select(
                                        Some(self.preferences.send_shortcut),
                                        Message::SendShortcut
                                    )
                                    .options([
                                        SendShortcut::Enter,
                                        SendShortcut::ModEnterMultiline,
                                        SendShortcut::ModEnter,
                                    ])
                                    .wide()
                                    .into()
                                ),
                                cs,
                            ),
                            separator(),
                            shadcn_iced::collapsible::collapsible(
                                t.advanced_group,
                                setting_keyed(
                                    "Show skills in slash menu",
                                    t.slash_skills_title,
                                    t.slash_skills_desc,
                                    switch(self.preferences.show_skills_in_slash_menu)
                                        .on_toggle(Message::SlashSkills),
                                ),
                            )
                        ],
                    ))
                    .push(group_keyed(
                        "Follow-ups",
                        t.follow_ups_group,
                        providers::detail_row_keyed(
                            "Follow-up behavior",
                            t.follow_up_behavior_title,
                            Some(locale.follow_up_behavior_desc(
                                match self.preferences.send_shortcut {
                                    SendShortcut::Enter => Some("Ctrl + Enter"),
                                    SendShortcut::ModEnter => Some("Ctrl + Shift + Enter"),
                                    SendShortcut::ModEnterMultiline => None,
                                },
                            )),
                            Some(
                                row![
                                    (behavior != Preferences::DEFAULTS.follow_up_behavior).then(
                                        || style::icon_button(
                                            lucide::ROTATE_CCW,
                                            t.follow_up_reset_tooltip,
                                            ButtonStyle::Quiet,
                                            Some(Message::FollowUpBehavior(
                                                Preferences::DEFAULTS.follow_up_behavior
                                            )),
                                        )
                                    ),
                                    select(Some(behavior), Message::FollowUpBehavior).options([
                                        FollowUpBehavior::Queue,
                                        FollowUpBehavior::Steer
                                    ])
                                ]
                                .spacing(4)
                                .align_y(Center)
                                .into(),
                            ),
                            cs,
                        ),
                    ));
            }
            Page::Providers => {
                body = body
                    .push(providers::scope(&self.provider_editor, backend, cs))
                    .push(providers::view(
                        &self.provider_editor,
                        &self.favorite_models,
                        backend,
                        cs,
                        content_width,
                        viewport_height,
                    ));
                if !self.remote_selected() {
                    body = body.push(group(
                        pt.usage_group,
                        setting_keyed(
                            "Include other provider usage",
                            pt.include_other_usage_title,
                            pt.include_other_usage_desc,
                            switch(
                                backend
                                    .workspace
                                    .environment_preferences
                                    .include_other_provider_usage,
                            )
                            .disabled(backend.environment.is_none())
                            .on_toggle(|value| {
                                Message::Environment(EnvironmentChange::IncludeOtherProviderUsage(
                                    value,
                                ))
                            }),
                        ),
                    ));
                    use ice::provider::claude::IdleCompaction;
                    body = body.push(group(
                        t.advanced_group,
                        setting_keyed(
                            "Compact idle threads",
                            pt.compact_idle_title,
                            pt.compact_idle_env_desc,
                            providers::claude::idle_compaction_select(
                                backend
                                    .workspace
                                    .environment_preferences
                                    .idle_compaction
                                    .resolve(IdleCompaction::Default),
                                &[
                                    IdleCompaction::OnReturn,
                                    IdleCompaction::BeforeCacheExpires,
                                    IdleCompaction::Off,
                                ],
                                backend.environment.is_some(),
                                |v| Message::Environment(EnvironmentChange::IdleCompaction(v)),
                            ),
                        ),
                    ));
                    let mut title_models = vec![TitleModelOption {
                        slug: None,
                        label: pt.follow_thread_model.into(),
                    }];
                    if let Some(catalog) = providers.and_then(|catalogs| catalogs.get("codex")) {
                        title_models.extend(catalog.models.iter().map(|model| TitleModelOption {
                            slug: Some(model.slug.clone()),
                            label: model.name.clone(),
                        }));
                    }
                    let selected = title_models
                        .iter()
                        .find(|option| option.slug == self.title_model)
                        .cloned()
                        .or_else(|| {
                            self.title_model.as_ref().map(|slug| TitleModelOption {
                                slug: Some(slug.clone()),
                                label: locale.model_unavailable_label(slug),
                            })
                        });
                    body = body.push(group(
                        pt.text_generators_group,
                        setting_keyed(
                            "Thread title model",
                            pt.thread_title_model_title,
                            pt.thread_title_model_desc,
                            select(selected, |option: TitleModelOption| {
                                Message::TitleModel(option.slug)
                            })
                            .options(title_models)
                            .wide(),
                        ),
                    ));
                }
            }
            Page::Languages => body = body.push(self.languages.view(cs)),
            Page::Projects => {
                body = body
                    .push(panels::default_projects_dir(self))
                    .push(panels::projects(backend, cs));
                if let Some(project) = &self.project {
                    let save = project.can_save().then_some(Message::SaveProjectName);
                    let name = input(t.project_name_placeholder, &project.name).width(Fill);
                    let name = if project.saving.is_some() {
                        name
                    } else {
                        name.on_input(Message::ProjectName)
                    };
                    let name = if let Some(save) = &save {
                        name.on_submit(save.clone())
                    } else {
                        name
                    };
                    body = body.push(group(
                        t.project_details_group,
                        column![
                            container(
                                column![
                                    ui_text(t.project_name_label).size(scaled(13.0)),
                                    row![
                                        name,
                                        style::control(common.save, ButtonStyle::Primary)
                                            .size(ButtonSize::Sm)
                                            .on_press_maybe(save),
                                    ]
                                    .spacing(8)
                                    .align_y(Center),
                                    project.error.as_ref().map(|error| ui_text(error)
                                        .size(scaled(13.0))
                                        .color(cs.danger)),
                                ]
                                .spacing(8)
                            )
                            .padding([12, 10]),
                            separator(),
                            container(
                                column![
                                    ui_text(t.workspace_label).size(scaled(13.0)),
                                    ui_text(project.workspace.to_string_lossy())
                                        .size(scaled(12.0))
                                        .color(cs.muted),
                                ]
                                .spacing(6)
                            )
                            .padding([12, 10]),
                        ],
                    ));
                }
            }
            Page::Threads => {
                body = body.push(threads::view(self, backend));
            }
            Page::SourceControl => {
                body = body.push(panels::source_control(self, backend)).push(group(
                    t.pull_requests_group,
                    setting_keyed(
                        "Review guides (beta)",
                        t.review_guides_title,
                        t.review_guides_desc,
                        switch(backend.workspace.review_guides_enabled)
                            .disabled(backend.environment.is_none())
                            .on_toggle(Message::ReviewGuides),
                    ),
                ));
            }
            Page::Voice | Page::Snapshots | Page::Devices => {
                body = body.push(panels::placeholder(self.page, cs));
            }
            Page::ScheduledTasks => {
                body = body.push(self.scheduled.view(backend, cs));
            }
            page => {
                body = body.push(panels::view(page, self, backend, cs));
            }
        }
        let content = container(
            container(body)
                .max_width(content_width + 2.0 * horizontal_padding)
                .padding(Padding {
                    top: rem(1.25),
                    bottom: rem(3.0),
                    left: horizontal_padding,
                    right: horizontal_padding,
                }),
        )
        .center_x(Fill);
        let nav_divider = container(Space::new())
            .width(1)
            .height(Fill)
            .style(move |_| container::Style::default().background(cs.sidebar_divider));
        let view = row![
            nav,
            nav_divider,
            column![
                header,
                style::hairline_h(cs.border_subtle, 0.0),
                scrolling::vertical(content, |scroll| scroll
                    .id(navigation::CONTENT)
                    .height(Fill))
            ]
            .width(Fill)
        ]
        .into();
        match self.page {
            Page::ScheduledTasks => self.scheduled.overlay(view, backend, cs, size.height),
            Page::Appearance => self.theme_editor.overlay(view, cs, size.height),
            Page::Providers => self.provider_editor.overlay(view),
            Page::Environments => self.provider_editor.ssh.overlay(view),
            Page::Access => self.sharing.overlay(view, backend, cs, size.height),
            _ => view,
        }
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match File::open(path) {
        Ok(file) => serde_json::from_reader(file)
            .map(Some)
            .map_err(io::Error::from),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn group<'a>(title: &'a str, content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    group_keyed(title, title, content)
}

fn group_keyed<'a>(
    key: &str,
    title: &'a str,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let heading = container(ui_text(title).size(rem(1.0)).font(ui_font_semibold()))
        .padding([0.0, rem(1.0)])
        .height(rem(1.75))
        .align_y(Center);
    container(column![heading, card(content)].spacing(rem(0.625)))
        .id(navigation::row_id(key))
        .width(Fill)
        .into()
}

pub fn group_with_icon<'a>(
    key: &str,
    icon: impl Into<Element<'a, Message>>,
    title: &'a str,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let heading = container(
        row![
            icon.into(),
            ui_text(title).size(rem(1.0)).font(ui_font_semibold()),
        ]
        .spacing(rem(0.5))
        .align_y(Center),
    )
    .padding([0.0, rem(1.0)])
    .height(rem(1.75))
    .align_y(Center);
    container(column![heading, card(content)].spacing(rem(0.625)))
        .id(navigation::row_id(key))
        .width(Fill)
        .into()
}

pub fn separator<'a, M: 'a>() -> Element<'a, M> {
    container(Space::new().width(Fill).height(1))
        .style(|theme: &iced::Theme| {
            let dark = theme.extended_palette().is_dark;
            let border = shadcn_iced::tokens(theme).palette.border;
            container::Style {
                background: Some(border.scale_alpha(if dark { 0.36 } else { 0.78 }).into()),
                ..Default::default()
            }
        })
        .into()
}

pub fn vertical_separator<'a, M: 'a>() -> Element<'a, M> {
    container(Space::new().width(1).height(Fill))
        .style(|theme: &iced::Theme| {
            let dark = theme.extended_palette().is_dark;
            let border = shadcn_iced::tokens(theme).palette.border;
            container::Style {
                background: Some(border.scale_alpha(if dark { 0.36 } else { 0.78 }).into()),
                ..Default::default()
            }
        })
        .into()
}

pub fn card<'a>(content: impl Into<Element<'a, Message>>) -> iced::widget::Container<'a, Message> {
    container(content)
        .width(Fill)
        .padding(1)
        .clip(true)
        .style(|theme| {
            let dark = theme.extended_palette().is_dark;
            let palette = shadcn_iced::tokens(theme).palette;
            container::Style {
                background: Some(palette.card.into()),
                border: iced::border::rounded(Radius::LG)
                    .width(1)
                    .color(palette.border.scale_alpha(if dark { 0.55 } else { 0.85 })),
                ..Default::default()
            }
        })
}

fn diff_layout_select(layout: DiffLayout) -> Element<'static, Message> {
    select(Some(layout), Message::DiffLayout)
        .options([DiffLayout::Unified, DiffLayout::Split])
        .into()
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ProfileOption(BackgroundProfile);

impl std::fmt::Display for ProfileOption {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let t = i18n::settings();
        formatter.write_str(match self.0 {
            BackgroundProfile::Balanced => t.bg_balanced,
            BackgroundProfile::Performance => t.bg_performance,
            BackgroundProfile::BatterySaver => t.bg_battery_saver,
        })
    }
}

fn background_profile_select(backend: &Context<'_>) -> Element<'static, Message> {
    let current = backend
        .workspace
        .environment_preferences
        .background_activity
        .profile;
    select(Some(ProfileOption(current)), |ProfileOption(profile)| {
        Message::Environment(EnvironmentChange::BackgroundProfile(profile))
    })
    .options(
        [
            BackgroundProfile::Balanced,
            BackgroundProfile::Performance,
            BackgroundProfile::BatterySaver,
        ]
        .map(ProfileOption),
    )
    .into()
}

fn setting<'a>(
    title: &'a str,
    description: impl Into<String>,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    setting_keyed(title, title, description, control)
}

fn setting_keyed<'a>(
    key: &'a str,
    title: &'a str,
    description: impl Into<String>,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    setting_with_description(
        key,
        title,
        ui_text(description.into())
            .size(text_xs())
            .line_height(1.5)
            .style(|theme| text::Style {
                color: Some(shadcn_iced::tokens(theme).palette.muted_foreground),
            }),
        control,
    )
}

fn setting_with_description<'a>(
    key: &'a str,
    title: &'a str,
    description: impl Into<Element<'a, Message>>,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let label = column![
        ui_text(title)
            .size(text_sm())
            .font(ui_font_medium())
            .line_height(1.43),
        description.into(),
    ]
    .width(Fill)
    .spacing(rem(0.25));
    container(
        row![label, control.into()]
            .spacing(rem(1.0))
            .align_y(Center),
    )
    .id(navigation::row_id(key))
    .padding([rem(0.5625), rem(1.0)])
    .width(Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_follow_up_shortcuts_only_reverse_one_submission() {
        use FollowUpBehavior::{Queue, Steer};
        for (shortcut, prompt, needs_control) in [
            (SendShortcut::Enter, "hello\nworld", false),
            (SendShortcut::ModEnter, "hello", true),
            (SendShortcut::ModEnterMultiline, "hello", false),
            (SendShortcut::ModEnterMultiline, "hello\r\nworld", true),
        ] {
            assert_eq!(
                shortcut.submission(prompt, true, needs_control, false),
                Some(false)
            );
            assert_eq!(
                shortcut.submission(prompt, true, true, needs_control),
                Some(true)
            );
            assert_eq!(shortcut.submission(prompt, true, false, true), None);
            assert_ne!(
                shortcut.submission(prompt, false, true, needs_control),
                Some(true)
            );
        }
        for (default, opposite) in [(Steer, Queue), (Queue, Steer)] {
            assert_eq!(default.resolve(true, true), opposite);
            assert_eq!(default.resolve(true, false), default);
            for alternate in [false, true] {
                assert_eq!(default.resolve(false, alternate), Queue);
            }
        }
    }

    #[test]
    fn update_channel_survives_saving_other_desktop_preferences() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let config = directory.path().join("config.toml");
        std::fs::write(&config, "[desktop]\nupdate_channel = \"stable\"\n")?;
        let mut settings = Settings::load_for_test(directory.path());
        assert_eq!(settings.desktop_updates.channel(), Channel::Stable);
        settings.update(Message::ChatFontSize(16));
        let settings = Settings::load_for_test(directory.path());
        assert_eq!(settings.desktop_updates.channel(), Channel::Stable);
        assert_eq!(settings.preferences.typography.chat_size, 16);
        Ok(())
    }

    #[test]
    fn new_preferences_round_trip_with_existing_favorites() -> io::Result<()> {
        use ice::logging::LogLevel;
        let directory = tempfile::tempdir()?;
        std::fs::write(
            directory.path().join("desktop-settings.json"),
            r#"{
                "send_with_enter": false,
                "favorite_models": [{"instanceId":"codex","model":"favorite"}]
            }"#,
        )?;
        let mut settings = Settings::load_for_test(directory.path());
        assert!(settings.error.is_none());
        assert_eq!(settings.preferences.render_engine, RenderEngine::Auto);
        assert_eq!(settings.preferences.send_shortcut, SendShortcut::ModEnter);
        assert_eq!(
            settings.preferences.follow_up_behavior,
            FollowUpBehavior::Steer
        );
        settings.update(Message::FollowUpBehavior(FollowUpBehavior::Queue));
        assert!(settings.preferences.auto_settle_threads);
        assert!(settings.title_model.is_none());
        assert_eq!(settings.usage_preferences(), &usage::Preferences::default());

        settings.update(Message::TitleModel(Some("title-model".into())));
        assert_eq!(settings.preferences.log_level, LogLevel::Info);
        assert!(!settings.preferences.memory_diagnostics);
        settings.update(Message::MemoryDiagnostics(true));
        settings.update(Message::LogLevel(LogLevel::Debug));
        settings.update(Message::RenderEngine(RenderEngine::Cpui));
        settings.update(Message::AutoSettleThreads(false));
        settings.update(Message::TimeFormat(TimeFormat::TwelveHour));
        settings.update(Message::ChatFontSize(16));
        settings.update(Message::TerminalFont(Some(
            "Maple Mono Normal NF CN".into(),
        )));
        settings.update(Message::ConfirmArchive(true));
        let usage = usage::Preferences {
            metric: usage::Metric::Tokens,
            period: usage::Period::Week,
            hidden_providers: ice::usage::Provider::READERS.into_iter().collect(),
        };
        settings.save_usage_preferences(&usage);
        settings.toggle_favorite(ModelSelection {
            instance_id: "codex".into(),
            model: "another-favorite".into(),
        })?;

        let mut saved = Settings::load_for_test(directory.path());
        assert!(saved.error.is_none());
        assert_eq!(saved.preferences.render_engine, RenderEngine::Cpui);
        assert_eq!(saved.preferences.log_level, LogLevel::Debug);
        assert!(saved.preferences.memory_diagnostics);
        assert_eq!(saved.preferences.send_shortcut, SendShortcut::ModEnter);
        assert_eq!(
            saved.preferences.follow_up_behavior,
            FollowUpBehavior::Queue
        );
        assert!(!saved.preferences.auto_settle_threads);
        assert_eq!(saved.preferences.time_format, TimeFormat::TwelveHour);
        assert_eq!(saved.preferences.typography.chat_size, 16);
        assert!(saved.preferences.confirm_archive);
        assert_eq!(saved.title_model.as_deref(), Some("title-model"));
        assert_eq!(
            saved.terminal_font.as_deref(),
            Some("Maple Mono Normal NF CN")
        );
        assert_eq!(saved.usage_preferences(), &usage);
        assert_eq!(saved.favorite_models, settings.favorite_models);
        assert_eq!(saved.favorite_models[0].model, "favorite");
        assert!(directory.path().join("config.toml").is_file());
        assert!(directory.path().join("desktop-settings.json").is_file());
        saved.update(Message::RestoreDefaults);
        let reset = Settings::load_for_test(directory.path());
        assert_eq!(reset.preferences.render_engine, RenderEngine::Auto);
        assert_eq!(reset.preferences.log_level, LogLevel::Info);
        assert!(!reset.preferences.memory_diagnostics);
        assert!(reset.terminal_font.is_none());
        assert_eq!(reset.favorite_models, saved.favorite_models);
        Ok(())
    }

    #[test]
    fn language_preference_persists_defaults_to_system_and_resets() -> io::Result<()> {
        let _guard = i18n::LocaleGuard::enter(Locale::En);
        let directory = tempfile::tempdir()?;
        let mut settings = Settings::load_for_test(directory.path());
        assert_eq!(settings.preferences.language, Language::System);
        assert_eq!(settings.locale(), Locale::En);
        assert_eq!(i18n::current(), Locale::En);

        settings.update(Message::DisplayLanguage(Language::ZhCn));
        assert_eq!(settings.preferences.language, Language::ZhCn);
        assert_eq!(settings.locale(), Locale::ZhCn);
        assert_eq!(i18n::current(), Locale::ZhCn);

        let reloaded = Settings::load_for_test(directory.path());
        assert_eq!(reloaded.preferences.language, Language::ZhCn);
        assert_eq!(reloaded.locale(), Locale::ZhCn);
        assert_eq!(i18n::current(), Locale::ZhCn);

        let mut resettable = Settings::load_with_locale(
            directory.path(),
            ConfigFile::new(directory.path().join("config.toml")),
            Locale::ZhCn,
            Channel::Nightly,
        );
        resettable.update(Message::DisplayLanguage(Language::En));
        assert_eq!(resettable.locale(), Locale::En);
        assert_eq!(i18n::current(), Locale::En);

        resettable.update(Message::RestoreDefaults);
        assert_eq!(resettable.preferences.language, Language::System);
        assert_eq!(resettable.locale(), Locale::ZhCn);
        assert_eq!(i18n::current(), Locale::ZhCn);
        Ok(())
    }

    #[test]
    fn animations_preference_persists_and_resets() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let mut settings = Settings::load_for_test(directory.path());
        assert!(settings.preferences.animations);

        settings.update(Message::Animations(false));
        assert!(!settings.preferences.animations);

        let mut reloaded = Settings::load_for_test(directory.path());
        assert!(!reloaded.preferences.animations);

        reloaded.update(Message::RestoreDefaults);
        assert!(reloaded.preferences.animations);
        Ok(())
    }
}
