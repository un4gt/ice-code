use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
};

use iced::{
    Center, Element, Fill,
    widget::{Space, column, container, row, text},
};
use serde::{Deserialize, Serialize};
use shadcn_iced::{
    breadcrumb::breadcrumb,
    card::{Size as CardSize, card},
    field::{Orientation, field},
    icon::lucide,
    kbd::kbd,
    scroll_area::scroll_area,
    select::{Size as SelectSize, select},
    separator::separator,
    sidebar::{item, sidebar, unlabeled_group},
    switch::switch,
};
use t3coder_core::orchestration::ModelSelection;
use t3coder_server::local::ProviderCatalog;

use super::{
    style::{self, Appearance, ButtonStyle, Colors},
    windows::Shortcut,
    workbench::SavedPanel,
};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Preferences {
    pub appearance: Appearance,
    pub show_details: bool,
    pub show_timestamps: bool,
    pub group_threads: bool,
    pub project_order: ProjectOrder,
    pub working_section: bool,
    pub auto_settle_threads: bool,
    pub send_with_enter: bool,
}

impl Preferences {
    const DEFAULTS: Self = Self {
        appearance: Appearance::Light,
        show_details: true,
        show_timestamps: false,
        group_threads: false,
        project_order: ProjectOrder::RecentActivity,
        working_section: true,
        auto_settle_threads: true,
        send_with_enter: true,
    };
}

impl Default for Preferences {
    fn default() -> Self {
        Self::DEFAULTS
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(in crate::app) enum ProjectOrder {
    RecentActivity,
    Name,
}

impl std::fmt::Display for ProjectOrder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::RecentActivity => "Last activity",
            Self::Name => "Project name",
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Page {
    #[default]
    General,
    Appearance,
    Keybindings,
    Providers,
}

impl Page {
    fn name(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Keybindings => "Keybindings",
            Self::Providers => "Providers",
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum Message {
    Page(Page),
    ShowDetails(bool),
    ShowTimestamps(bool),
    GroupThreads(bool),
    ProjectOrder(ProjectOrder),
    WorkingSection(bool),
    AutoSettleThreads(bool),
    SendWithEnter(bool),
    Appearance(Appearance),
    TitleModel(Option<String>),
    RestoreDefaults,
    RefreshProviders,
    Close,
}

pub(super) enum Action {
    None,
    RefreshProviders,
    Close,
}

pub(super) struct Settings {
    pub preferences: Preferences,
    pub favorite_models: Vec<ModelSelection>,
    pub title_model: Option<String>,
    right_panel_tabs: Vec<SavedPanel>,
    page: Page,
    file: PathBuf,
    error: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SavedSettings {
    #[serde(flatten)]
    preferences: Preferences,
    favorite_models: Vec<ModelSelection>,
    title_model: Option<String>,
    right_panel_tabs: Vec<SavedPanel>,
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
    pub(super) fn load(userdata: &Path) -> Self {
        let file = userdata.join("desktop-settings.json");
        let result = File::open(&file)
            .and_then(|file| serde_json::from_reader(file).map_err(io::Error::from));
        let (saved, error) = match result {
            Ok(saved) => (saved, None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                (SavedSettings::default(), None)
            }
            Err(error) => (
                SavedSettings::default(),
                Some(format!("Could not read desktop settings: {error}")),
            ),
        };
        Self {
            preferences: saved.preferences,
            favorite_models: saved.favorite_models,
            title_model: saved.title_model,
            right_panel_tabs: saved.right_panel_tabs,
            page: Page::General,
            file,
            error,
        }
    }

    pub(super) fn toggle_favorite(&mut self, model: ModelSelection) -> io::Result<()> {
        let mut favorites = self.favorite_models.clone();
        if let Some(index) = favorites.iter().position(|favorite| favorite == &model) {
            favorites.remove(index);
        } else {
            favorites.push(model);
        }
        self.save_with_favorites(&favorites)?;
        self.favorite_models = favorites;
        Ok(())
    }

    pub(super) fn right_panel_tabs(&self) -> Vec<SavedPanel> {
        self.right_panel_tabs.clone()
    }

    pub(super) fn save_right_panel_tabs(&mut self, tabs: Vec<SavedPanel>) -> io::Result<()> {
        if self.right_panel_tabs != tabs {
            self.right_panel_tabs = tabs;
            self.save()?;
        }
        Ok(())
    }

    pub(super) fn update(&mut self, message: Message) -> Action {
        match message {
            Message::Close => return Action::Close,
            Message::RefreshProviders => return Action::RefreshProviders,
            Message::Page(page) => {
                self.page = page;
                return Action::None;
            }
            Message::ShowDetails(show) => self.preferences.show_details = show,
            Message::ShowTimestamps(show) => self.preferences.show_timestamps = show,
            Message::GroupThreads(grouped) => self.preferences.group_threads = grouped,
            Message::ProjectOrder(order) => self.preferences.project_order = order,
            Message::WorkingSection(show) => self.preferences.working_section = show,
            Message::AutoSettleThreads(enabled) => self.preferences.auto_settle_threads = enabled,
            Message::SendWithEnter(enabled) => self.preferences.send_with_enter = enabled,
            Message::Appearance(appearance) => self.preferences.appearance = appearance,
            Message::TitleModel(model) => self.title_model = model,
            Message::RestoreDefaults => {
                self.preferences = Preferences::DEFAULTS;
                self.title_model = None;
            }
        }
        self.error = self
            .save()
            .err()
            .map(|error| format!("Could not save desktop settings: {error}"));
        Action::None
    }

    fn save(&self) -> io::Result<()> {
        self.save_with_favorites(&self.favorite_models)
    }

    fn save_with_favorites(&self, favorites: &[ModelSelection]) -> io::Result<()> {
        #[derive(Serialize)]
        struct State<'a> {
            #[serde(flatten)]
            preferences: Preferences,
            favorite_models: &'a [ModelSelection],
            #[serde(skip_serializing_if = "Option::is_none")]
            title_model: Option<&'a str>,
            #[serde(skip_serializing_if = "<[SavedPanel]>::is_empty")]
            right_panel_tabs: &'a [SavedPanel],
        }

        let directory = self.file.parent().expect("settings directory");
        std::fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer_pretty(
            file.as_file_mut(),
            &State {
                preferences: self.preferences,
                favorite_models: favorites,
                title_model: self.title_model.as_deref(),
                right_panel_tabs: &self.right_panel_tabs,
            },
        )?;
        file.as_file().sync_all()?;
        file.persist(&self.file).map_err(|error| error.error)?;
        Ok(())
    }

    pub(super) fn view<'a>(
        &'a self,
        providers: Option<&'a ProviderCatalog>,
        cs: Colors,
    ) -> Element<'a, Message> {
        let mut pages = unlabeled_group();
        for page in [
            Page::General,
            Page::Appearance,
            Page::Keybindings,
            Page::Providers,
        ] {
            pages = pages.item(
                item(page.name())
                    .active(page == self.page)
                    .on_press(Message::Page(page)),
            );
        }
        let nav = sidebar()
            .header(container(text("Settings").size(19)).padding(8))
            .group(pages)
            .width(208.0);
        let header = row![
            breadcrumb()
                .separator(lucide::SLASH)
                .item(text("Settings").size(14).color(cs.muted))
                .page(self.page.name()),
            Space::new().width(Fill),
            style::control("Restore defaults", ButtonStyle::Quiet)
                .on_press(Message::RestoreDefaults),
            style::icon_button(
                lucide::X,
                "Close Settings",
                ButtonStyle::Quiet,
                Some(Message::Close)
            ),
        ]
        .spacing(9)
        .align_y(Center)
        .padding([10, 22]);
        let mut body = column![].spacing(24).width(Fill);
        if let Some(error) = &self.error {
            body = body.push(text(error).size(14).color(cs.danger));
        }
        match self.page {
            Page::General => {
                body = body
                    .push(group(
                        "Sidebar",
                        column![
                            setting(
                                "Project grouping",
                                "Group threads under their workspace.",
                                switch(self.preferences.group_threads)
                                    .on_toggle(Message::GroupThreads),
                            ),
                            separator(),
                            setting(
                                "Project order",
                                "Choose the order of workspaces in the sidebar.",
                                select(Some(self.preferences.project_order), Message::ProjectOrder)
                                    .options([ProjectOrder::RecentActivity, ProjectOrder::Name])
                                    .size(SelectSize::Sm)
                                    .width(146)
                                    .align_item_with_trigger(false),
                            ),
                            separator(),
                            setting(
                                "Working section",
                                "Keep active threads together in the recent threads list.",
                                switch(self.preferences.working_section)
                                    .on_toggle(Message::WorkingSection),
                            ),
                            separator(),
                            setting(
                                "Automatically settle threads",
                                "Settle threads after 7 days without activity. Enabled by default.",
                                switch(self.preferences.auto_settle_threads)
                                    .on_toggle(Message::AutoSettleThreads),
                            ),
                        ],
                    ))
                    .push(group(
                        "Conversation",
                        column![
                            setting(
                                "Workspace details",
                                "Show the directory and model beside the conversation.",
                                switch(self.preferences.show_details)
                                    .on_toggle(Message::ShowDetails),
                            ),
                            separator(),
                            setting(
                                "Message timestamps",
                                "Show the time beside messages in the conversation.",
                                switch(self.preferences.show_timestamps)
                                    .on_toggle(Message::ShowTimestamps),
                            ),
                            separator(),
                            setting(
                                "Send with Enter",
                                "Use Shift+Enter for a new line. Ctrl+Enter always sends.",
                                switch(self.preferences.send_with_enter)
                                    .on_toggle(Message::SendWithEnter),
                            ),
                        ],
                    ));
            }
            Page::Keybindings => {
                let shortcuts = [
                    ("Search threads", "Ctrl+F"),
                    ("New thread", "Ctrl+N"),
                    ("Open workspace", "Ctrl+O"),
                    ("Settings", "Ctrl+,"),
                    ("Usage", "Ctrl+Shift+U"),
                    ("Model picker", Shortcut::MODEL_PICKER_LABEL),
                    ("Select model in picker", "Ctrl+1–9"),
                    ("Go back", "Alt+Left"),
                    ("Go forward", "Alt+Right"),
                    (
                        "Send prompt",
                        if self.preferences.send_with_enter {
                            "Enter"
                        } else {
                            "Ctrl+Enter"
                        },
                    ),
                    ("New line", "Shift+Enter"),
                ];
                let shortcuts = column(shortcuts.into_iter().map(|(label, key)| {
                    row![text(label).size(14).width(Fill), kbd(key)]
                        .align_y(Center)
                        .padding([8, 12])
                        .into()
                }))
                .spacing(1);
                body = body.push(group("Desktop shortcuts", shortcuts));
            }
            Page::Appearance => {
                body = body.push(group(
                    "Colors",
                    setting(
                        "Theme",
                        "Set the colors of this desktop window.",
                        select(Some(self.preferences.appearance), Message::Appearance)
                            .options(Appearance::ALL)
                            .size(SelectSize::Sm)
                            .width(146)
                            .align_item_with_trigger(false),
                    ),
                ));
            }
            Page::Providers => {
                let status = match providers {
                    Some(catalog) if catalog.available => {
                        format!("Ready · {} models", catalog.models.len())
                    }
                    Some(catalog) => catalog
                        .error
                        .clone()
                        .unwrap_or_else(|| "Checking Codex…".into()),
                    None => "Waiting for the local service".into(),
                };
                let mut title_models = vec![TitleModelOption {
                    slug: None,
                    label: "Follow thread model".into(),
                }];
                if let Some(catalog) = providers {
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
                            label: format!("{slug} (unavailable)"),
                        })
                    });
                body = body.push(group(
                    "Codex",
                    column![
                        setting(
                            "Status",
                            status,
                            style::control("Refresh", ButtonStyle::Quiet)
                                .disabled(providers.is_none())
                                .on_press(Message::RefreshProviders),
                        ),
                        separator(),
                        setting(
                            "Thread title model",
                            "Choose the model Codex uses to generate thread titles.",
                            select(selected, |option: TitleModelOption| {
                                Message::TitleModel(option.slug)
                            })
                            .options(title_models)
                            .size(SelectSize::Sm)
                            .width(220)
                            .align_item_with_trigger(false),
                        ),
                    ],
                ));
            }
        }
        let content = container(container(body).max_width(845).padding([28, 28])).center_x(Fill);
        row![
            nav,
            column![header, separator(), scroll_area(content).height(Fill)].width(Fill)
        ]
        .into()
    }
}

fn group<'a>(title: &'a str, content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    card()
        .title(title)
        .size(CardSize::Sm)
        .content(content)
        .content_padding([0, 6])
        .width(Fill)
        .into()
}

fn setting<'a>(
    title: &'a str,
    description: impl Into<String>,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    container(
        field(title, control)
            .description(description)
            .orientation(Orientation::Responsive),
    )
    .padding([12, 10])
    .width(Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let mut settings = Settings::load(directory.path());
        assert!(settings.error.is_none());
        assert!(!settings.preferences.send_with_enter);
        assert!(settings.preferences.auto_settle_threads);
        assert!(settings.title_model.is_none());

        settings.update(Message::TitleModel(Some("title-model".into())));
        settings.update(Message::AutoSettleThreads(false));
        settings.toggle_favorite(ModelSelection {
            instance_id: "codex".into(),
            model: "another-favorite".into(),
        })?;

        let saved = Settings::load(directory.path());
        assert!(saved.error.is_none());
        assert!(!saved.preferences.send_with_enter);
        assert!(!saved.preferences.auto_settle_threads);
        assert_eq!(saved.title_model.as_deref(), Some("title-model"));
        assert_eq!(saved.favorite_models, settings.favorite_models);
        assert_eq!(saved.favorite_models[0].model, "favorite");
        Ok(())
    }
}
