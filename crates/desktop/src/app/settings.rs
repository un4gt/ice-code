use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
};

use ice_ui::select::{Size as SelectSize, select};
use iced::{
    Center, Element, Fill, Padding, Size, Task,
    widget::{Space, column, container, row, text, text_editor},
};
use serde::{Deserialize, Serialize};
use shadcn_iced::{
    breadcrumb::breadcrumb,
    button::Size as ButtonSize,
    dialog, font,
    icon::lucide,
    input::input,
    kbd::kbd,
    primitive::{
        Labelled, Layer,
        layer::{Animation, auto_focus},
    },
    separator::{separator, vertical_separator},
    switch::switch,
};
use t3coder_core::{
    config::ConfigFile,
    environment::{BackgroundProfile, Preferences as EnvironmentPreferences, WritingStyleMode},
    orchestration::{ModelSelection, Project, ThreadMutation},
};
use uuid::Uuid;

use super::{
    backend::Backend,
    i18n::{self, Language, Locale},
    scrolling,
    style::{self, Appearance, ButtonStyle, Colors},
    updater::Channel,
    updates, usage,
    windows::KeyPress,
    workbench::{self, SavedPanel},
};

pub(super) mod appearance;
pub(super) mod keybindings;
mod languages;
mod models;
mod navigation;
mod panels;
pub(super) mod providers;
pub(super) mod scheduled;
pub(super) mod sharing;
pub(super) mod threads;
pub(super) mod typography;

// T3 expresses Settings layout in rem. Keep the desktop density in logical
// pixels so Iced can apply the window's display scale exactly once.
const fn rem(value: f32) -> f32 {
    12.8 * value
}

const TEXT_SM: f32 = rem(0.875);
const TEXT_XS: f32 = rem(0.75);

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub(super) struct Preferences {
    pub language: Language,
    pub appearance: Appearance,
    pub in_app_notifications: bool,
    pub notification_mode: super::notifications::Mode,
    pub show_details: bool,
    pub show_timestamps: bool,
    pub show_skills_in_slash_menu: bool,
    pub time_format: TimeFormat,
    pub group_threads: bool,
    pub project_order: ProjectOrder,
    pub working_section: bool,
    pub confirm_unpin: bool,
    pub confirm_archive: bool,
    pub confirm_delete: bool,
    pub auto_settle_threads: bool,
    #[serde(alias = "send_with_enter", deserialize_with = "read_send_shortcut")]
    pub send_shortcut: SendShortcut,
    pub follow_up_behavior: FollowUpBehavior,
    pub chat_width: ChatWidth,
    pub diff_layout: DiffLayout,
    pub typography: typography::Typography,
    pub pull_requests_in_app: bool,
}

impl Preferences {
    const DEFAULTS: Self = Self {
        language: Language::System,
        appearance: Appearance::Light,
        in_app_notifications: false,
        notification_mode: super::notifications::Mode::Off,
        show_details: true,
        show_timestamps: false,
        show_skills_in_slash_menu: true,
        time_format: TimeFormat::TwentyFourHour,
        group_threads: false,
        project_order: ProjectOrder::RecentActivity,
        working_section: true,
        confirm_unpin: false,
        confirm_archive: false,
        confirm_delete: true,
        auto_settle_threads: true,
        send_shortcut: SendShortcut::Enter,
        follow_up_behavior: FollowUpBehavior::Steer,
        chat_width: ChatWidth::Comfortable,
        diff_layout: DiffLayout::Unified,
        typography: typography::Typography::DEFAULTS,
        pull_requests_in_app: true,
    };
}

impl Default for Preferences {
    fn default() -> Self {
        Self::DEFAULTS
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(in crate::app) enum TimeFormat {
    TwelveHour,
    TwentyFourHour,
}

impl TimeFormat {
    pub(in crate::app) fn clock(self, date: time::OffsetDateTime) -> String {
        let hour = date.hour();
        let minute = date.minute();
        match self {
            Self::TwelveHour => {
                let suffix = if hour >= 12 { "PM" } else { "AM" };
                let hour = if hour.is_multiple_of(12) {
                    12
                } else {
                    hour % 12
                };
                format!("{hour}:{minute:02} {suffix}")
            }
            Self::TwentyFourHour => format!("{hour:02}:{minute:02}"),
        }
    }
    pub(in crate::app) const fn label(self, locale: Locale) -> &'static str {
        let t = locale.settings();
        match self {
            Self::TwelveHour => t.time_12h,
            Self::TwentyFourHour => t.time_24h,
        }
    }
}

impl std::fmt::Display for TimeFormat {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.label(Locale::En))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(in crate::app) enum SendShortcut {
    Enter,
    ModEnterMultiline,
    ModEnter,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(in crate::app) enum FollowUpBehavior {
    Queue,
    Steer,
}

impl FollowUpBehavior {
    pub(in crate::app) fn resolve(self, can_steer: bool, alternate: bool) -> Self {
        match (can_steer, alternate, self) {
            (false, _, _) => Self::Queue,
            (true, true, Self::Queue) => Self::Steer,
            (true, true, Self::Steer) => Self::Queue,
            _ => self,
        }
    }
    pub(in crate::app) const fn label(self, locale: Locale) -> &'static str {
        let t = locale.settings();
        match self {
            Self::Queue => t.follow_up_queue,
            Self::Steer => t.follow_up_steer,
        }
    }
}

impl std::fmt::Display for FollowUpBehavior {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.label(Locale::En))
    }
}

impl SendShortcut {
    pub(in crate::app) fn key(self, prompt: &str) -> &'static str {
        match self {
            Self::ModEnter => "Ctrl+Enter",
            Self::ModEnterMultiline if prompt.contains(['\r', '\n']) => "Ctrl+Enter",
            _ => "Enter",
        }
    }

    pub(in crate::app) fn alternate_key(self, prompt: &str) -> &'static str {
        if self.key(prompt) == "Enter" {
            "Ctrl+Enter"
        } else {
            "Ctrl+Shift+Enter"
        }
    }

    pub(in crate::app) fn submission(
        self,
        prompt: &str,
        running: bool,
        control: bool,
        shift: bool,
    ) -> Option<bool> {
        let requires_control = self.key(prompt) != "Enter";
        if running && control && shift == requires_control {
            Some(true)
        } else if !shift && (control || !requires_control) {
            Some(false)
        } else {
            None
        }
    }
    pub(in crate::app) const fn label(self, locale: Locale) -> &'static str {
        let t = locale.settings();
        match self {
            Self::Enter => t.send_shortcut_enter,
            Self::ModEnterMultiline => t.send_shortcut_multiline,
            Self::ModEnter => t.send_shortcut_always,
        }
    }
}

impl std::fmt::Display for SendShortcut {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.label(Locale::En))
    }
}

fn read_send_shortcut<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<SendShortcut, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        Shortcut(SendShortcut),
        SendWithEnter(bool),
    }
    Ok(match Stored::deserialize(deserializer)? {
        Stored::Shortcut(shortcut) => shortcut,
        Stored::SendWithEnter(true) => SendShortcut::Enter,
        Stored::SendWithEnter(false) => SendShortcut::ModEnter,
    })
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(in crate::app) enum ChatWidth {
    Comfortable,
    Wide,
    Full,
}

impl ChatWidth {
    const fn label(self, locale: Locale) -> &'static str {
        let t = locale.settings();
        match self {
            Self::Comfortable => t.chat_width_comfortable,
            Self::Wide => t.chat_width_wide,
            Self::Full => t.chat_width_full,
        }
    }
}

impl std::fmt::Display for ChatWidth {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.label(Locale::En))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(in crate::app) enum DiffLayout {
    Unified,
    Split,
}

impl DiffLayout {
    const fn label(self, locale: Locale) -> &'static str {
        let t = locale.settings();
        match self {
            Self::Unified => t.diff_unified,
            Self::Split => t.diff_split,
        }
    }
}

impl std::fmt::Display for DiffLayout {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.label(Locale::En))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(in crate::app) enum ProjectOrder {
    RecentActivity,
    Name,
}

impl ProjectOrder {
    const fn label(self, locale: Locale) -> &'static str {
        let t = locale.settings();
        match self {
            Self::RecentActivity => t.project_order_recent,
            Self::Name => t.project_order_name,
        }
    }
}

impl std::fmt::Display for ProjectOrder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.label(Locale::En))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Page {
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
    Maintenance,
    Labs,
    About,
    Licenses,
    Archive,
}

impl Page {
    fn name(self, locale: Locale) -> &'static str {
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
            Self::Maintenance => t.page_maintenance,
            Self::Labs => t.page_labs,
            Self::About => t.page_about,
            Self::Licenses => t.page_licenses,
            Self::Archive => t.page_archive,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum Message {
    Sharing(sharing::Message),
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
    DisplayLanguage(Language),
    InAppNotifications(bool),
    NotificationMode(super::notifications::Mode),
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
    Theme(appearance::Message),
    ChatFont(typography::TextFont),
    ChatFontSize(u8),
    InputFont(typography::TextFont),
    InputFontSize(u8),
    WrapCode(bool),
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
    Close,
    Dismiss,
}

pub(super) enum Action {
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
        Box<t3coder_core::orchestration::ScheduledTaskSettings>,
    ),
    DeleteTask(Uuid),
    Theme(appearance::Change),
    SaveTheme(String, Box<t3coder_core::environment::ThemeFile>),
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
pub(super) enum EnvironmentChange {
    StartWorktreeFromRemote(bool),
    WorktreeDirectory(Option<PathBuf>),
    ProviderUpdateChecks(bool),
    IncludeOtherProviderUsage(bool),
    IdleCompaction(t3coder_core::provider::claude::IdleCompaction),
    BackgroundProfile(BackgroundProfile),
    WritingStyle(WritingStyleMode),
    WritingInstructions(String),
    FollowTemplates(bool),
}

impl EnvironmentChange {
    pub(super) fn apply(self, preferences: &mut EnvironmentPreferences) {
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

pub(super) struct Settings {
    pub sharing: sharing::State,
    pub desktop_updates: updates::State,
    pub preferences: Preferences,
    pub system_theme: iced::theme::Mode,
    system_locale: Locale,
    pub favorite_models: Vec<ModelSelection>,
    pub title_model: Option<String>,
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
    thread_scope: Option<String>,
    writing_draft: Option<text_editor::Content>,
    open: bool,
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

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct DeviceSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    update_channel: Option<Channel>,
    #[serde(flatten)]
    preferences: Preferences,
    favorite_models: Vec<ModelSelection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    title_model: Option<String>,
    keybindings: keybindings::Keybindings,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct SavedState {
    #[cfg(windows)]
    wsl: sharing::wsl::Target,
    right_panel_tabs: Vec<SavedPanel>,
    usage: usage::Preferences,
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
    #[cfg(windows)]
    pub(super) fn start_wsl(&mut self) -> Task<Message> {
        self.sharing.start_wsl(self.state.wsl.clone())
    }
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn show(&mut self, project: Option<&Project>) {
        self.open = true;
        self.query.clear();
        self.delete_thread = None;
        self.recording_binding = None;
        self.select_project(project);
        if self.project.is_some() {
            self.page = Page::Projects;
        }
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

    pub(super) fn set_error(&mut self, error: String) {
        self.error = Some(error);
    }

    pub(super) fn key_press(&mut self, press: &KeyPress) -> Action {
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

    pub(super) fn dismiss(&mut self) -> Action {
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
        if self.page == Page::Providers && self.provider_editor.is_adding() {
            return self.update(Message::Provider(providers::Message::Cancel));
        }
        if !self.query.is_empty() {
            return self.update(Message::Search(String::new()));
        }
        self.update(Message::Close)
    }

    pub(super) fn load(userdata: &Path, config: ConfigFile) -> Self {
        Self::load_with_locale(userdata, config, i18n::detect_system_locale())
    }

    fn load_with_locale(userdata: &Path, config: ConfigFile, system_locale: Locale) -> Self {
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
            device = config
                .update_section("desktop", legacy.device.clone(), |_| Ok(()))
                .map(|(device, ())| Some(device))
                .unwrap_or_else(|cause| {
                    error = Some(format!(
                        "Could not write {}: {cause}",
                        config.path().display()
                    ));
                    None
                });
        }
        let saved = device.unwrap_or(legacy.device);
        Self {
            desktop_updates: updates::State::new(saved.update_channel),
            preferences: saved.preferences,
            system_theme: iced::theme::Mode::None,
            system_locale,
            favorite_models: saved.favorite_models,
            title_model: saved.title_model,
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
            scheduled: scheduled::State::default(),
            theme_editor: appearance::Editor::default(),
            thread_scope: None,
            writing_draft: None,
            open: false,
            project: None,
            config,
            state_file,
            error,
        }
    }

    pub(super) fn locale(&self) -> Locale {
        self.preferences.language.resolve(self.system_locale)
    }

    pub(super) fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }

    #[cfg(test)]
    pub(super) fn load_for_test(userdata: &Path) -> Self {
        Self::load_with_locale(
            userdata,
            ConfigFile::new(userdata.join("config.toml")),
            Locale::En,
        )
    }

    #[cfg(test)]
    pub(super) fn toggle_favorite(&mut self, model: ModelSelection) -> io::Result<()> {
        self.edit_device(|device| {
            let favorites = &mut device.favorite_models;
            if let Some(index) = favorites.iter().position(|favorite| favorite == &model) {
                favorites.remove(index);
            } else {
                favorites.push(model);
            }
        })
    }

    pub(super) fn right_panel_tabs(&self) -> Vec<SavedPanel> {
        self.state.right_panel_tabs.clone()
    }

    pub(super) fn usage_preferences(&self) -> &usage::Preferences {
        &self.state.usage
    }

    pub(super) fn usage_config(&self) -> ConfigFile {
        self.config.clone()
    }

    pub(super) fn save_usage_preferences(&mut self, preferences: &usage::Preferences) {
        if &self.state.usage != preferences {
            let mut state = self.state.clone();
            state.usage = preferences.clone();
            if let Err(error) = self.save_state(state) {
                self.set_error(format!("Could not save usage preferences: {error}"));
            }
        }
    }

    pub(super) fn save_right_panel_tabs(&mut self, tabs: Vec<SavedPanel>) -> io::Result<()> {
        if self.state.right_panel_tabs != tabs {
            let mut state = self.state.clone();
            state.right_panel_tabs = tabs;
            self.save_state(state)?;
        }
        Ok(())
    }

    pub(super) fn update(&mut self, message: Message) -> Action {
        match message {
            #[cfg(windows)]
            Message::Sharing(sharing::Message::Wsl(target)) => {
                let mut saved = self.state.clone();
                saved.wsl = target.clone();
                if let Err(e) = self.save_state(saved) {
                    self.set_error(e.to_string());
                    return Action::None;
                }
                Action::Sharing(sharing::Message::Wsl(target))
            }
            Message::Sharing(message) => Action::Sharing(message),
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
                self.open = false;
                self.delete_thread = None;
                self.recording_binding = None;
                Action::None
            }
            Message::RefreshProviders => Action::RefreshProviders,
            Message::Language(message) => self.update_language(message),
            Message::Provider(message) => self.update_provider(message),
            Message::ReviewGuides(enabled) => Action::ReviewGuides(enabled),
            Message::Page(page) => {
                self.page = page;
                self.query.clear();
                self.delete_thread = None;
                self.recording_binding = None;
                Action::Task(navigation::scroll_to_top())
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
                let locale = self.locale();
                if let Some(chord) = &value
                    && !chord.is_empty()
                    && let Some(existing) = self.keybindings.conflict(command, chord, locale)
                {
                    self.set_error(match locale {
                        Locale::En => format!("{chord} is already assigned to {existing}"),
                        Locale::ZhCn => format!("{chord} 已分配给“{existing}”"),
                    });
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
                if let Some(result) = navigation::search(&self.query, self.locale()).next() {
                    self.page = result.page;
                    self.query.clear();
                    Action::Task(navigation::reveal(result.key))
                } else {
                    Action::None
                }
            }
            Message::Reveal(page, key) => {
                self.page = page;
                self.query.clear();
                Action::Task(navigation::reveal(key))
            }
            Message::SelectProject(project) => {
                self.select_project(Some(&project));
                Action::None
            }
            Message::OpenThread(thread) => {
                self.open = false;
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
                let title = self.locale().settings().worktree_location_title;
                Action::Task(Task::perform(
                    super::backend::blocking(move || {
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
            Message::DiffLayout(layout) => {
                self.change(|device| device.preferences.diff_layout = layout)
            }
            Message::PullRequestsInApp(enabled) => {
                self.change(|device| device.preferences.pull_requests_in_app = enabled)
            }
            Message::Theme(message) => {
                let locale = self.locale();
                match self.theme_editor.update(message, locale) {
                    Ok(action) => action,
                    Err(error) => {
                        self.set_error(error);
                        Action::None
                    }
                }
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
            Message::WrapCode(wrap) => {
                self.change(|device| device.preferences.typography.wrap_code = wrap)
            }
            Message::TitleModel(model) => self.change(|device| device.title_model = model),
            Message::RestoreDefaults => self.change(|device| {
                device.preferences = Preferences::DEFAULTS;
                device.title_model = None;
                device.keybindings.0.clear();
            }),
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
            preferences: self.preferences,
            favorite_models: self.favorite_models.clone(),
            title_model: self.title_model.clone(),
            keybindings: self.keybindings.clone(),
        };
        let (device, ()) = self.config.update_section("desktop", initial, |device| {
            edit(device);
            Ok(())
        })?;
        self.preferences = device.preferences;
        self.favorite_models = device.favorite_models;
        self.title_model = device.title_model;
        self.keybindings = device.keybindings;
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

    pub(super) fn overlay<'a>(
        &'a self,
        base: Element<'a, workbench::Message>,
        viewport: Size,
        backend: &'a Backend,
        cs: Colors,
    ) -> Element<'a, workbench::Message> {
        let inset = if viewport.width.min(viewport.height) >= rem(64.0) {
            rem(2.5)
        } else {
            rem(1.5)
        };
        let panel: Element<'a, Message> = if self.open {
            let size = Size::new(
                (viewport.width - 2.0 * inset).clamp(1.0, rem(80.0)),
                (viewport.height - 2.0 * inset).clamp(1.0, rem(60.0)),
            );
            container(self.view(backend, cs, size, viewport.height))
                .id("settings-dialog")
                .width(size.width)
                .height(size.height)
                .padding(1)
                .style(move |theme| iced::widget::container::Style {
                    background: Some(cs.background.into()),
                    border: iced::border::rounded(rem(1.0))
                        .color(shadcn_iced::tokens(theme).palette.border)
                        .width(1),
                    ..Default::default()
                })
                .into()
        } else {
            Space::new().into()
        };
        Layer::new(base, panel.map(workbench::Message::Settings), self.open)
            .animation(Animation::None)
            .padding(inset)
            .backdrop_with(dialog::backdrop)
            .on_dismiss(workbench::Message::Settings(Message::Dismiss))
            .into()
    }

    fn view<'a>(
        &'a self,
        backend: &'a Backend,
        cs: Colors,
        size: Size,
        viewport_height: f32,
    ) -> Element<'a, Message> {
        let locale = self.locale();
        let t = locale.settings();
        let common = locale.common();
        let pt = locale.providers();
        let providers = backend.providers.as_ref();
        let nav = navigation::sidebar(self.page, &self.query, cs, locale);
        let content_area = size.width - 2.0 - navigation::SIDEBAR_WIDTH;
        let horizontal_padding = if size.width >= rem(40.0) {
            rem(1.5)
        } else {
            rem(1.25)
        };
        let content_width = (content_area.min(rem(56.0)) - 2.0 * horizontal_padding).max(1.0);
        let header = row![
            breadcrumb()
                .separator(lucide::SLASH)
                .item(text(common.settings).size(TEXT_SM).color(cs.muted))
                .item(text(self.page.name(locale)).size(TEXT_SM).color(cs.text)),
            Space::new().width(Fill),
            (self.page == Page::General).then(|| {
                style::control_with(
                    row![
                        lucide::ROTATE_CCW.sized(13),
                        text(t.restore_device_defaults).size(TEXT_XS)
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
            }),
            auto_focus(style::icon_button(
                lucide::X,
                t.close_settings,
                ButtonStyle::Quiet,
                Some(Message::Close)
            )),
        ]
        .spacing(9)
        .align_y(Center)
        .height(rem(3.0) - 1.0)
        .padding(Padding::ZERO.left(rem(1.25)).right(rem(0.5)));
        let mut body = column![].spacing(rem(2.0)).width(Fill);
        match self.page {
            Page::General => {
                let language_select = Language::ALL.into_iter().fold(
                    select(Some(self.preferences.language), Message::DisplayLanguage),
                    |control, lang| {
                        control.option(lang, lang.option_label(locale, self.system_locale))
                    },
                );
                let notif_select = super::notifications::Mode::ALL.into_iter().fold(
                    select(
                        Some(self.preferences.notification_mode),
                        Message::NotificationMode,
                    ),
                    |control, mode| control.option(mode, locale.notification_mode_label(mode)),
                );
                body = body
                    .push(group(
                        t.language_group,
                        setting_keyed(
                            "Display language",
                            t.language_title,
                            t.language_description,
                            language_select.size(SelectSize::Sm).width(200),
                        ),
                    ))
                    .push(group(
                        t.notifications_group,
                        column![
                            setting_keyed(
                                "Thread notifications",
                                t.thread_notifications_title,
                                t.thread_notifications_desc,
                                notif_select.size(SelectSize::Sm).width(200),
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
                                    .option(
                                        ProjectOrder::RecentActivity,
                                        ProjectOrder::RecentActivity.label(locale),
                                    )
                                    .option(ProjectOrder::Name, ProjectOrder::Name.label(locale))
                                    .size(SelectSize::Sm)
                                    .width(146)
                                    .align_item_with_trigger(false),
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
                                    .option(
                                        TimeFormat::TwelveHour,
                                        TimeFormat::TwelveHour.label(locale),
                                    )
                                    .option(
                                        TimeFormat::TwentyFourHour,
                                        TimeFormat::TwentyFourHour.label(locale),
                                    )
                                    .size(SelectSize::Sm)
                                    .width(146),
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
                    row![text(label).size(14).width(Fill), kbd(key)]
                        .align_y(Center)
                        .padding([8, 12])
                        .into()
                }))
                .spacing(1);
                body = body.push(group(t.context_shortcuts_group, shortcuts));
            }
            Page::Appearance => {
                body = body
                    .push(appearance::view(self, backend, cs))
                    .push(group(
                        t.interface_group,
                        column![
                            setting_keyed(
                                "Chat width",
                                t.chat_width_title,
                                t.chat_width_desc,
                                select(Some(self.preferences.chat_width), Message::ChatWidth)
                                    .option(
                                        ChatWidth::Comfortable,
                                        ChatWidth::Comfortable.label(locale),
                                    )
                                    .option(ChatWidth::Wide, ChatWidth::Wide.label(locale))
                                    .option(ChatWidth::Full, ChatWidth::Full.label(locale))
                                    .size(SelectSize::Sm)
                                    .width(146),
                            ),
                            separator(),
                            setting_keyed(
                                "Thread details",
                                t.thread_details_title,
                                t.thread_details_desc,
                                switch(self.preferences.show_details)
                                    .on_toggle(Message::ShowDetails),
                            ),
                        ],
                    ))
                    .push(typography::view(self.preferences.typography, locale));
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
                                        Message::SendShortcut,
                                    )
                                    .option(SendShortcut::Enter, SendShortcut::Enter.label(locale),)
                                    .option(
                                        SendShortcut::ModEnterMultiline,
                                        SendShortcut::ModEnterMultiline.label(locale),
                                    )
                                    .option(
                                        SendShortcut::ModEnter,
                                        SendShortcut::ModEnter.label(locale),
                                    )
                                    .size(SelectSize::Sm)
                                    .width(
                                        if self.preferences.send_shortcut
                                            == SendShortcut::ModEnterMultiline
                                        {
                                            229
                                        } else {
                                            160
                                        }
                                    )
                                    .into(),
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
                            Some(locale.follow_up_behavior_desc(self.preferences.send_shortcut)),
                            Some(
                                row![
                                    (behavior != Preferences::DEFAULTS.follow_up_behavior).then(
                                        || style::icon_button(
                                            lucide::ROTATE_CCW,
                                            t.follow_up_reset_tooltip,
                                            ButtonStyle::Quiet,
                                            Some(Message::FollowUpBehavior(
                                                Preferences::DEFAULTS.follow_up_behavior,
                                            )),
                                        )
                                    ),
                                    select(Some(behavior), Message::FollowUpBehavior)
                                        .option(
                                            FollowUpBehavior::Queue,
                                            FollowUpBehavior::Queue.label(locale),
                                        )
                                        .option(
                                            FollowUpBehavior::Steer,
                                            FollowUpBehavior::Steer.label(locale),
                                        )
                                        .align_item_with_trigger(false)
                                        .size(SelectSize::Sm)
                                        .width(160)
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
                    .push(providers::scope(&self.provider_editor, backend, cs, locale))
                    .push(providers::view(
                        &self.provider_editor,
                        &self.favorite_models,
                        backend,
                        cs,
                        content_width,
                        viewport_height,
                        locale,
                    ));
                if !self.provider_editor.use_remote {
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
                            .disabled(backend.session.is_none())
                            .on_toggle(|value| {
                                Message::Environment(EnvironmentChange::IncludeOtherProviderUsage(
                                    value,
                                ))
                            }),
                        ),
                    ));
                    use t3coder_core::provider::claude::IdleCompaction;
                    body = body.push(group(
                        t.advanced_group,
                        setting(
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
                                backend.session.is_some(),
                                locale,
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
                            .size(SelectSize::Sm)
                            .width(220)
                            .align_item_with_trigger(false),
                        ),
                    ));
                }
            }
            Page::Languages => body = body.push(self.languages.view(cs, locale)),
            Page::Projects => {
                body = body.push(panels::projects(backend, cs, locale));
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
                                    text(t.project_name_label).size(13),
                                    row![
                                        name,
                                        style::control(common.save, ButtonStyle::Primary)
                                            .size(ButtonSize::Sm)
                                            .on_press_maybe(save),
                                    ]
                                    .spacing(8)
                                    .align_y(Center),
                                    project
                                        .error
                                        .as_ref()
                                        .map(|error| text(error).size(13).color(cs.danger)),
                                ]
                                .spacing(8)
                            )
                            .padding([12, 10]),
                            separator(),
                            container(
                                column![
                                    text(t.workspace_label).size(13),
                                    text(project.workspace.to_string_lossy())
                                        .size(12)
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
                            .disabled(backend.session.is_none())
                            .on_toggle(Message::ReviewGuides),
                    ),
                ));
            }
            Page::Voice | Page::Snapshots | Page::Devices => {
                body = body.push(panels::placeholder(self.page, cs, locale));
            }
            Page::ScheduledTasks => {
                body = body.push(self.scheduled.view(backend, cs, locale));
            }
            page => {
                body = body.push(panels::view(page, self, backend, cs));
            }
        }
        let content = container(
            container(body)
                .max_width(content_width + 2.0 * horizontal_padding)
                .padding(Padding {
                    top: rem(1.5),
                    bottom: rem(3.0),
                    left: horizontal_padding,
                    right: horizontal_padding,
                }),
        )
        .center_x(Fill);
        let view = row![
            nav,
            vertical_separator(),
            column![
                header,
                separator(),
                scrolling::vertical(content, |scroll| scroll
                    .id(navigation::CONTENT)
                    .height(Fill))
            ]
            .width(Fill)
        ]
        .into();
        match self.page {
            Page::ScheduledTasks => self
                .scheduled
                .overlay(view, backend, cs, size.height, locale),
            Page::Appearance => self.theme_editor.overlay(view, cs, size.height, locale),
            Page::Providers => self.provider_editor.add_dialog(view, locale),
            Page::Access => self.sharing.overlay(view, size.height, locale),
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
    key: &'a str,
    title: &'a str,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let heading = container(text(title).size(rem(1.0)).font(font::semibold()))
        .padding([0.0, rem(1.0)])
        .height(rem(1.75))
        .align_y(Center);
    container(column![heading, card(content)].spacing(rem(0.625)))
        .id(navigation::row_id(key))
        .width(Fill)
        .into()
}

fn card<'a>(content: impl Into<Element<'a, Message>>) -> iced::widget::Container<'a, Message> {
    container(content)
        .width(Fill)
        .padding(1)
        .clip(true)
        .style(|theme| {
            let palette = shadcn_iced::tokens(theme).palette;
            container::Style {
                background: Some(palette.background.into()),
                border: iced::border::rounded(rem(0.75))
                    .width(1)
                    .color(palette.border),
                ..Default::default()
            }
        })
}

fn diff_layout_select(layout: DiffLayout, locale: Locale) -> Element<'static, Message> {
    select(Some(layout), Message::DiffLayout)
        .option(DiffLayout::Unified, DiffLayout::Unified.label(locale))
        .option(DiffLayout::Split, DiffLayout::Split.label(locale))
        .width(146)
        .size(SelectSize::Sm)
        .into()
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ProfileOption(BackgroundProfile);

impl ProfileOption {
    const fn label(self, locale: Locale) -> &'static str {
        let t = locale.settings();
        match self.0 {
            BackgroundProfile::Balanced => t.bg_balanced,
            BackgroundProfile::Performance => t.bg_performance,
            BackgroundProfile::BatterySaver => t.bg_battery_saver,
        }
    }
}

impl std::fmt::Display for ProfileOption {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.label(Locale::En))
    }
}

fn background_profile_select(backend: &Backend, locale: Locale) -> Element<'static, Message> {
    let current = backend
        .workspace
        .environment_preferences
        .background_activity
        .profile;
    select(Some(ProfileOption(current)), |ProfileOption(profile)| {
        Message::Environment(EnvironmentChange::BackgroundProfile(profile))
    })
    .option(
        ProfileOption(BackgroundProfile::Balanced),
        ProfileOption(BackgroundProfile::Balanced).label(locale),
    )
    .option(
        ProfileOption(BackgroundProfile::Performance),
        ProfileOption(BackgroundProfile::Performance).label(locale),
    )
    .option(
        ProfileOption(BackgroundProfile::BatterySaver),
        ProfileOption(BackgroundProfile::BatterySaver).label(locale),
    )
    .width(146)
    .size(SelectSize::Sm)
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
    let label = column![
        text(title)
            .size(TEXT_SM)
            .font(font::medium())
            .line_height(1.43),
        text(description.into())
            .size(TEXT_XS)
            .line_height(1.5)
            .style(|theme| text::Style {
                color: Some(shadcn_iced::tokens(theme).palette.muted_foreground),
            }),
    ]
    .width(Fill)
    .spacing(rem(0.25));
    container(Labelled::new(
        row![label, control.into()]
            .spacing(rem(1.0))
            .align_y(Center),
    ))
    .id(navigation::row_id(key))
    .padding([rem(0.75), rem(1.0)])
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
        settings.update(Message::AutoSettleThreads(false));
        settings.update(Message::TimeFormat(TimeFormat::TwelveHour));
        settings.update(Message::ChatFontSize(16));
        settings.update(Message::ConfirmArchive(true));
        let mut usage = usage::Usage::default();
        let _ = usage.update(usage::Message::Metric(usage::Metric::Tokens), None);
        let _ = usage.update(usage::Message::Period(usage::Period::Week), None);
        let _ = usage.update(usage::Message::Provider(None), None);
        settings.save_usage_preferences(usage.preferences());
        settings.toggle_favorite(ModelSelection {
            instance_id: "codex".into(),
            model: "another-favorite".into(),
        })?;

        let saved = Settings::load_for_test(directory.path());
        assert!(saved.error.is_none());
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
        assert_eq!(saved.usage_preferences(), usage.preferences());
        assert_eq!(saved.favorite_models, settings.favorite_models);
        assert_eq!(saved.favorite_models[0].model, "favorite");
        assert!(directory.path().join("config.toml").is_file());
        assert!(directory.path().join("desktop-settings.json").is_file());
        Ok(())
    }

    #[test]
    fn language_preference_persists_defaults_to_system_and_resets() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        std::fs::write(
            directory.path().join("config.toml"),
            "[desktop]\nupdate_channel = \"nightly\"\n",
        )?;
        let mut settings = Settings::load_for_test(directory.path());
        assert_eq!(settings.preferences.language, Language::System);
        assert_eq!(settings.locale(), Locale::En);

        let _ = settings.update(Message::DisplayLanguage(Language::ZhCn));
        assert_eq!(settings.locale(), Locale::ZhCn);
        let reloaded = Settings::load_for_test(directory.path());
        assert_eq!(reloaded.preferences.language, Language::ZhCn);
        assert_eq!(reloaded.locale(), Locale::ZhCn);

        let _ = settings.update(Message::DisplayLanguage(Language::En));
        let reloaded = Settings::load_for_test(directory.path());
        assert_eq!(reloaded.preferences.language, Language::En);
        assert_eq!(reloaded.locale(), Locale::En);

        let _ = settings.update(Message::RestoreDefaults);
        let reloaded = Settings::load_for_test(directory.path());
        assert_eq!(reloaded.preferences.language, Language::System);
        Ok(())
    }
}
