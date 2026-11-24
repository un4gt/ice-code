use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
};

use iced::{
    Center, Element, Fill,
    widget::{Space, column, container, pick_list, row, scrollable, text, toggler},
};
use serde::{Deserialize, Serialize};
use t3coder_server::local::ProviderCatalog;

use super::style::{self, Appearance, ButtonStyle, Colors, Icon};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Preferences {
    pub appearance: Appearance,
    pub show_details: bool,
    pub show_timestamps: bool,
    pub group_threads: bool,
    pub project_order: ProjectOrder,
    pub working_section: bool,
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
    SendWithEnter(bool),
    Appearance(Appearance),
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
    page: Page,
    file: PathBuf,
    error: Option<String>,
}

impl Settings {
    pub(super) fn load(userdata: &Path) -> Self {
        let file = userdata.join("desktop-settings.json");
        let result = File::open(&file)
            .and_then(|file| serde_json::from_reader(file).map_err(io::Error::from));
        let (preferences, error) = match result {
            Ok(preferences) => (preferences, None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (Preferences::DEFAULTS, None),
            Err(error) => (
                Preferences::DEFAULTS,
                Some(format!("Could not read desktop settings: {error}")),
            ),
        };
        Self {
            preferences,
            page: Page::General,
            file,
            error,
        }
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
            Message::SendWithEnter(enabled) => self.preferences.send_with_enter = enabled,
            Message::Appearance(appearance) => self.preferences.appearance = appearance,
            Message::RestoreDefaults => self.preferences = Preferences::DEFAULTS,
        }
        self.error = self
            .save()
            .err()
            .map(|error| format!("Could not save desktop settings: {error}"));
        Action::None
    }

    fn save(&self) -> io::Result<()> {
        let directory = self.file.parent().expect("settings directory");
        std::fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer_pretty(file.as_file_mut(), &self.preferences)?;
        file.as_file().sync_all()?;
        file.persist(&self.file).map_err(|error| error.error)?;
        Ok(())
    }

    pub(super) fn view<'a>(
        &'a self,
        providers: Option<&'a ProviderCatalog>,
        cs: Colors,
    ) -> Element<'a, Message> {
        let mut nav = column![text("Settings").size(19)].spacing(8);
        for page in [
            Page::General,
            Page::Appearance,
            Page::Keybindings,
            Page::Providers,
        ] {
            let variant = if page == self.page {
                ButtonStyle::Selected
            } else {
                ButtonStyle::Quiet
            };
            nav = nav.push(
                style::control(page.name(), cs, variant)
                    .width(Fill)
                    .on_press(Message::Page(page)),
            );
        }
        let nav = style::surface(nav.padding(16), cs.sidebar, None, 0.0)
            .width(208)
            .height(Fill);
        let header = row![
            text("Settings").size(14).color(cs.muted),
            text("/").color(cs.muted),
            text(self.page.name()).size(15),
            Space::new().width(Fill),
            style::control("Restore defaults", cs, ButtonStyle::Quiet)
                .on_press(Message::RestoreDefaults),
            style::icon_button(
                Icon::Close,
                "Close Settings",
                cs,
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
                                toggler(self.preferences.group_threads)
                                    .on_toggle(Message::GroupThreads),
                                cs,
                            ),
                            style::divider(cs),
                            setting(
                                "Project order",
                                "Choose the order of workspaces in the sidebar.",
                                pick_list(
                                    [ProjectOrder::RecentActivity, ProjectOrder::Name],
                                    Some(self.preferences.project_order),
                                    Message::ProjectOrder
                                ),
                                cs,
                            ),
                            style::divider(cs),
                            setting(
                                "Working section",
                                "Keep active threads together in the recent threads list.",
                                toggler(self.preferences.working_section)
                                    .on_toggle(Message::WorkingSection),
                                cs,
                            )
                        ],
                        cs,
                    ))
                    .push(group(
                        "Conversation",
                        column![
                            setting(
                                "Workspace details",
                                "Show the directory and model beside the conversation.",
                                toggler(self.preferences.show_details)
                                    .on_toggle(Message::ShowDetails),
                                cs
                            ),
                            style::divider(cs),
                            setting(
                                "Message timestamps",
                                "Show the time beside messages in the conversation.",
                                toggler(self.preferences.show_timestamps)
                                    .on_toggle(Message::ShowTimestamps),
                                cs
                            ),
                            style::divider(cs),
                            setting(
                                "Send with Enter",
                                "Use Shift+Enter for a new line. Ctrl+Enter always sends.",
                                toggler(self.preferences.send_with_enter)
                                    .on_toggle(Message::SendWithEnter),
                                cs,
                            ),
                        ],
                        cs,
                    ));
            }
            Page::Keybindings => {
                let shortcuts = [
                    ("Search threads", "Ctrl+F"),
                    ("New thread", "Ctrl+N"),
                    ("Open workspace", "Ctrl+O"),
                    ("Settings", "Ctrl+,"),
                    ("Usage", "Ctrl+Shift+U"),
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
                    row![
                        text(label).size(14).width(Fill),
                        style::surface(text(key).size(12), cs.surface, Some(cs.line), 5.0)
                            .padding([4, 7])
                    ]
                    .align_y(Center)
                    .padding([8, 12])
                    .into()
                }))
                .spacing(1);
                body = body.push(group("Desktop shortcuts", shortcuts, cs));
            }
            Page::Appearance => {
                body = body.push(group(
                    "Colors",
                    setting(
                        "Theme",
                        "Set the colors of this desktop window.",
                        pick_list(
                            Appearance::ALL,
                            Some(self.preferences.appearance),
                            Message::Appearance,
                        ),
                        cs,
                    ),
                    cs,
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
                body = body.push(group(
                    "Agents",
                    setting(
                        "Codex",
                        status,
                        style::control("Refresh", cs, ButtonStyle::Quiet)
                            .on_press_maybe(providers.map(|_| Message::RefreshProviders)),
                        cs,
                    ),
                    cs,
                ));
            }
        }
        let content = container(container(body).max_width(845).padding([28, 28])).center_x(Fill);
        row![
            nav,
            column![header, style::divider(cs), scrollable(content).height(Fill)].width(Fill)
        ]
        .into()
    }
}

fn group<'a>(
    title: &'a str,
    content: impl Into<Element<'a, Message>>,
    cs: Colors,
) -> Element<'a, Message> {
    column![
        text(title).size(17),
        style::surface(content, cs.background, Some(cs.line), 12.0).width(Fill)
    ]
    .spacing(12)
    .into()
}

fn setting<'a>(
    title: &'a str,
    description: impl Into<String>,
    control: impl Into<Element<'a, Message>>,
    cs: Colors,
) -> Element<'a, Message> {
    row![
        column![
            text(title).size(15),
            text(description.into()).size(13).color(cs.muted)
        ]
        .spacing(5)
        .width(Fill),
        control.into(),
    ]
    .spacing(20)
    .padding(16)
    .align_y(Center)
    .into()
}
