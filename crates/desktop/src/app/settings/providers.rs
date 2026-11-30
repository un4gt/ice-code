pub(in crate::app) mod remote;

use std::io;

use iced::{
    Center, Element, Fill, Padding,
    widget::{
        Id, Space, button, column, container, operation, row, scrollable::AbsoluteOffset, text,
    },
};
use shadcn_iced::{
    button::Size,
    dialog::dialog,
    font,
    icon::lucide,
    input::input,
    primitive::Pressable,
    select::{Size as SelectSize, select},
    separator::{separator, vertical_separator},
    switch::switch,
    tokens,
};
use t3coder_core::{
    orchestration::ModelSelection,
    provider::{ModelOrder, ModelPreferencesPatch, VisibilityChange},
};
use t3coder_server::local::{ProviderCatalog, ProviderDriver, Session};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{Action, Message as SettingsMessage, Settings, navigation, setting};
use crate::app::{
    backend::Backend,
    brand, scrolling,
    style::{self, ButtonStyle, Colors},
};

const DETAIL: Id = Id::new("provider-details");
const ADD_PROVIDER: &str = "Add provider";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct Draft {
    id: String,
    driver: ProviderDriver,
    display_name: String,
    command: String,
    enabled: bool,
    create: bool,
}

impl Draft {
    fn edit(catalog: &ProviderCatalog) -> Self {
        Self {
            id: catalog.instance_id.clone(),
            driver: catalog.driver,
            display_name: catalog.display_name.clone(),
            command: catalog.command.clone().unwrap_or_default(),
            enabled: catalog.enabled,
            create: false,
        }
    }

    fn acp() -> Self {
        Self {
            id: String::new(),
            driver: ProviderDriver::Acp,
            display_name: String::new(),
            command: String::new(),
            enabled: true,
            create: true,
        }
    }
}

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Select(String),
    Pairing(String),
    Connect,
    Disconnect,
    Remote(bool),
    RefreshRemote,
    Paired(Result<remote::Remote, String>),
    RemoteSnapshot(u64, Result<Box<remote::Snapshot>, String>),
    Project(Option<String>),
    Inherit(String),
    ModelInput(String),
    Apply(Change),
    Edit(Draft),
    AddAcp,
    Toggle(String, bool),
    Save,
    Saved(Result<(), String>),
    Cancel,
}

#[derive(Clone, Debug)]
pub(in crate::app) enum Change {
    Preferences(ModelPreferencesPatch),
    Custom(String, String, bool),
    Configure(Draft),
    Toggle(String, bool),
    Project(String, String, Option<bool>),
}

impl Change {
    pub(in crate::app) async fn apply(self, session: &Session) -> io::Result<()> {
        match self {
            Self::Preferences(patch) => session.set_model_preferences(patch),
            Self::Custom(id, slug, add) => session.set_custom_model(&id, &slug, add).await,
            Self::Configure(draft) => {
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
            }
            Self::Toggle(id, enabled) => session.set_provider_enabled(id, enabled).await,
            Self::Project(project, id, enabled) => {
                session.set_project_provider(&[project], &id, enabled).await
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Editor {
    project: Option<String>,
    model_input: String,
    pairing: String,
    connecting: bool,
    remote: Option<remote::Remote>,
    remote_snapshot: Option<remote::Snapshot>,
    pub(super) use_remote: bool,
    generation: u64,
    watch: Option<iced::task::Handle>,
    selected: Option<String>,
    draft: Option<Draft>,
    pending: Option<Change>,
}

impl Editor {
    pub(super) fn connection(&self) -> Element<'_, SettingsMessage> {
        if self.remote.is_some() {
            return setting(
                "Remote environment",
                self.remote_snapshot
                    .as_ref()
                    .map_or("Connecting…", |s| &s.label),
                style::control("Disconnect", ButtonStyle::Quiet)
                    .on_press_maybe(self.pending.is_none().then(|| message(Message::Disconnect))),
            );
        }
        setting(
            "Remote environment",
            "Connect with the pairing URL printed by ice-server.",
            row![
                input("Pairing URL", &self.pairing)
                    .secure(true)
                    .on_input(|value| message(Message::Pairing(value)))
                    .width(210),
                style::control(
                    if self.connecting {
                        "Connecting…"
                    } else {
                        "Connect"
                    },
                    ButtonStyle::Quiet
                )
                .on_press_maybe(
                    (!self.connecting && !self.pairing.is_empty())
                        .then(|| message(Message::Connect))
                )
            ]
            .spacing(6),
        )
    }

    fn select_environment(&mut self, remote: bool) {
        self.use_remote = remote;
        self.project = None;
        self.selected = None;
        self.draft = None;
        self.model_input.clear();
    }

    fn save(&mut self, change: Change) -> Action {
        self.pending = Some(change.clone());
        if !self.use_remote {
            return Action::ConfigureProvider(change);
        }
        let payload = self
            .remote_snapshot
            .as_ref()
            .ok_or_else(|| io::Error::other("Remote environment is unavailable"))
            .and_then(|snapshot| snapshot.patch(change));
        let remote = self.remote.clone();
        Action::Task(iced::Task::perform(
            async move {
                let remote =
                    remote.ok_or_else(|| io::Error::other("Remote environment disconnected"))?;
                remote.call("server.updateSettings", payload?).await
            },
            |result| message(Message::Saved(result.map_err(|e| e.to_string()))),
        ))
    }

    pub(super) fn is_adding(&self) -> bool {
        self.draft.as_ref().is_some_and(|draft| draft.create)
    }

    pub(super) fn add_dialog<'a>(
        &self,
        base: Element<'a, SettingsMessage>,
    ) -> Element<'a, SettingsMessage> {
        let Some(draft) = self.draft.as_ref().filter(|draft| draft.create) else {
            return base;
        };
        let saving = self.pending.is_some();
        let can_save = !saving
            && !draft.id.trim().is_empty()
            && (!draft.enabled || !draft.command.trim().is_empty());
        let id = draft.clone();
        let name = draft.clone();
        let command = draft.clone();
        let activation = draft.clone();
        dialog(base, true)
            .title(ADD_PROVIDER)
            .description("Connect an ACP agent using its local command.")
            .width(480.0)
            .on_close(message(Message::Cancel))
            .content(column![
                setting(
                    "Provider ID",
                    "Identifier used in configuration and model selections.",
                    input("my-agent", &draft.id).on_input_maybe((!saving).then_some(
                        move |value| {
                            message(Message::Edit(Draft {
                                id: value,
                                ..id.clone()
                            }))
                        }
                    )),
                ),
                setting(
                    "Display name",
                    "Name shown in the model picker.",
                    input("ACP", &draft.display_name).on_input_maybe((!saving).then_some(
                        move |value| {
                            message(Message::Edit(Draft {
                                display_name: value,
                                ..name.clone()
                            }))
                        }
                    )),
                ),
                setting(
                    "Command",
                    "Executable and arguments used to start the agent.",
                    input("", &draft.command).on_input_maybe((!saving).then_some(move |value| {
                        message(Message::Edit(Draft {
                            command: value,
                            ..command.clone()
                        }))
                    })),
                ),
                setting(
                    "Enabled",
                    "Make this provider available to new threads.",
                    switch(draft.enabled)
                        .disabled(saving)
                        .on_toggle(move |enabled| {
                            message(Message::Edit(Draft {
                                enabled,
                                ..activation.clone()
                            }))
                        }),
                ),
            ])
            .footer(
                row![
                    style::control("Cancel", ButtonStyle::Quiet)
                        .on_press_maybe((!saving).then_some(message(Message::Cancel))),
                    style::control(
                        if saving { "Saving…" } else { ADD_PROVIDER },
                        ButtonStyle::Primary
                    )
                    .on_press_maybe(can_save.then_some(message(Message::Save))),
                ]
                .spacing(8),
            )
            .into()
    }
}

impl Settings {
    pub(in crate::app) fn paired_workspace(
        &self,
    ) -> Option<(u64, &remote::Remote, &remote::Snapshot)> {
        let editor = &self.provider_editor;
        Some((
            editor.generation,
            editor.remote.as_ref()?,
            editor.remote_snapshot.as_ref()?,
        ))
    }

    pub(in crate::app) fn remote_selected(&self) -> bool {
        self.provider_editor.use_remote
    }

    pub(super) fn update_provider(&mut self, message: Message) -> Action {
        let editor = &mut self.provider_editor;
        match message {
            Message::RemoteSnapshot(generation, result) => {
                if editor.generation == generation {
                    match result {
                        Ok(snapshot) => editor.remote_snapshot = Some(*snapshot),
                        Err(error) => {
                            editor.remote_snapshot = None;
                            editor.remote = None;
                            self.set_error(error);
                        }
                    }
                }
            }
            Message::Paired(result) => {
                editor.connecting = false;
                match result {
                    Ok(remote) => {
                        editor.remote_snapshot = None;
                        editor.remote = Some(remote.clone());
                        editor.select_environment(true);
                        editor.generation += 1;
                        let generation = editor.generation;
                        let (task, handle) = iced::Task::run(remote.watch(), move |result| {
                            SettingsMessage::Provider(Message::RemoteSnapshot(
                                generation,
                                result.map(Box::new),
                            ))
                        })
                        .abortable();
                        editor.watch = Some(handle.abort_on_drop());
                        return Action::Task(task);
                    }
                    Err(error) => self.set_error(error),
                }
            }
            Message::Saved(result) => {
                let pending = editor.pending.take();
                match (pending, result) {
                    (Some(Change::Configure(draft)), Ok(())) => {
                        editor.selected = Some(draft.id.trim().to_owned());
                        editor.draft = None;
                    }
                    (Some(Change::Toggle(id, enabled)), Ok(())) => {
                        if let Some(draft) = editor.draft.as_mut().filter(|draft| draft.id == id) {
                            draft.enabled = enabled;
                        }
                    }
                    (_, Err(error)) => self.set_error(error),
                    (Some(Change::Custom(..)), Ok(())) => editor.model_input.clear(),
                    (_, Ok(())) => {}
                }
            }
            _ if editor.pending.is_some() => {}
            Message::Connect if !editor.connecting => {
                editor.connecting = true;
                let link = std::mem::take(&mut editor.pairing);
                return Action::Task(iced::Task::perform(remote::Remote::pair(link), |result| {
                    SettingsMessage::Provider(Message::Paired(result.map_err(|e| e.to_string())))
                }));
            }
            Message::Connect => {}
            Message::Pairing(value) => editor.pairing = value,
            Message::Disconnect => {
                editor.generation += 1;
                editor.watch = None;
                editor.remote = None;
                editor.remote_snapshot = None;
                editor.select_environment(false);
            }
            Message::Remote(remote) => editor.select_environment(remote),
            Message::RefreshRemote => {
                if let Some(remote) = editor.remote.clone() {
                    return Action::Task(iced::Task::perform(
                        async move {
                            remote
                                .call("server.refreshProviders", serde_json::json!({}))
                                .await
                        },
                        |result| {
                            SettingsMessage::Provider(Message::Saved(
                                result.map_err(|e| e.to_string()),
                            ))
                        },
                    ));
                }
            }
            Message::ModelInput(input) => editor.model_input = input,
            Message::Apply(change) => {
                return editor.save(change);
            }
            Message::Select(id) => {
                editor.model_input.clear();
                if editor.selected.as_deref() != Some(&id) {
                    if editor.draft.as_ref().is_some_and(|draft| draft.id != id) {
                        editor.draft = None;
                    }
                    editor.selected = Some(id);
                    return Action::Task(operation::scroll_to(
                        DETAIL,
                        AbsoluteOffset { x: 0.0, y: 0.0 },
                    ));
                }
            }
            Message::Edit(draft) => editor.draft = Some(draft),
            Message::AddAcp => editor.draft = Some(Draft::acp()),
            Message::Cancel => editor.draft = None,
            Message::Project(project) => {
                editor.project = project;
                editor.draft = None;
            }
            Message::Inherit(id) => {
                if let Some(project) = editor.project.clone() {
                    return editor.save(Change::Project(project, id, None));
                }
            }
            Message::Toggle(id, enabled) => {
                if let Some(project) = editor.project.clone() {
                    return editor.save(Change::Project(project, id, Some(enabled)));
                }
                return editor.save(Change::Toggle(id, enabled));
            }
            Message::Save => {
                if let Some(draft) = editor.draft.clone() {
                    return editor.save(Change::Configure(draft));
                }
            }
        }
        Action::None
    }
}

fn message(value: Message) -> SettingsMessage {
    SettingsMessage::Provider(value)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Scope {
    project: Option<String>,
    label: String,
}

impl std::fmt::Display for Scope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

pub(super) fn scope(
    editor: &Editor,
    backend: &Backend,
    cs: Colors,
) -> Element<'static, SettingsMessage> {
    let environment = backend.session.as_ref().map_or_else(
        || "Local environment".into(),
        |session| session.environment().name.clone(),
    );
    let mut scopes = vec![Scope {
        project: None,
        label: "All projects".into(),
    }];
    let mut projects: Vec<_> = if editor.use_remote {
        editor
            .remote_snapshot
            .iter()
            .flat_map(|state| {
                state
                    .workspace
                    .projects
                    .values()
                    .map(|project| (&project.id, &project.title))
            })
            .collect()
    } else {
        backend
            .workspace
            .projects
            .values()
            .map(|p| (&p.id, &p.title))
            .collect()
    };
    projects.sort_by_key(|(id, title)| (*title, *id));
    scopes.extend(projects.into_iter().map(|(id, label)| Scope {
        project: Some(id.clone()),
        label: label.clone(),
    }));
    let remote_label = editor
        .remote_snapshot
        .as_ref()
        .map_or("Remote environment", |s| &s.label);
    let environments = vec![
        Scope {
            project: None,
            label: environment.clone(),
        },
        Scope {
            project: Some("remote".into()),
            label: remote_label.to_owned(),
        },
    ];
    let target = environments[usize::from(editor.use_remote)].clone();
    let selected = scopes
        .iter()
        .find(|scope| scope.project == editor.project)
        .cloned();
    container(
        row![
            text("Applying settings for").size(14).color(cs.muted),
            select(selected, |scope: Scope| message(Message::Project(
                scope.project
            )))
            .options(scopes)
            .size(SelectSize::Sm)
            .width(160),
            text("on").size(14).color(cs.muted),
            if editor.remote.is_some() || editor.use_remote {
                Element::from(
                    select(Some(target), |scope: Scope| {
                        message(Message::Remote(scope.project.is_some()))
                    })
                    .options(environments)
                    .size(SelectSize::Sm)
                    .width(170),
                )
            } else {
                scope_label(text(environment).size(14))
            }
        ]
        .spacing(6)
        .align_y(Center),
    )
    .padding([0, 16])
    .height(28)
    .width(Fill)
    .into()
}

fn scope_label<'a>(
    content: impl Into<Element<'a, SettingsMessage>>,
) -> Element<'a, SettingsMessage> {
    container(content)
        .padding([4, 8])
        .style(|theme| container::Style {
            background: Some(tokens(theme).palette.background.into()),
            border: iced::border::rounded(8.0)
                .width(1)
                .color(tokens(theme).palette.input),
            ..Default::default()
        })
        .into()
}

pub(super) fn view<'a>(
    editor: &'a Editor,
    device_favorites: &'a [ModelSelection],
    backend: &'a Backend,
    cs: Colors,
    content_width: f32,
    viewport_height: f32,
) -> Element<'a, SettingsMessage> {
    let (catalogs, preferences) = if editor.use_remote {
        let Some(state) = &editor.remote_snapshot else {
            return text("Waiting for the remote environment").into();
        };
        (Some(&state.providers), &state.preferences)
    } else {
        (
            backend.providers.as_ref(),
            &backend.workspace.environment_preferences,
        )
    };
    let mut catalogs = catalogs
        .into_iter()
        .flat_map(|entries| entries.values())
        .collect::<Vec<_>>();
    catalogs.sort_by_key(|catalog| match catalog.driver {
        ProviderDriver::Codex => 0,
        ProviderDriver::Claude => 1,
        ProviderDriver::OpenCode => 2,
        ProviderDriver::Pi => 3,
        ProviderDriver::Acp => 4,
    });
    let selected = editor
        .selected
        .as_deref()
        .and_then(|id| {
            catalogs
                .iter()
                .find(|catalog| catalog.instance_id == id)
                .copied()
        })
        .or_else(|| catalogs.first().copied());
    let selected_id = selected.map(|catalog| catalog.instance_id.as_str());
    let can_edit = (if editor.use_remote {
        editor.remote.is_some()
    } else {
        backend.session.is_some()
    }) && editor.pending.is_none();
    let add = (can_edit && !editor.use_remote).then_some(message(Message::AddAcp));
    let checked = last_checked(catalogs.iter().copied());
    let toolbar = row![
        text("Providers").size(16).font(font::semibold()),
        shadcn_iced::tooltip::tooltip(
            style::icon_control(lucide::PLUS, ButtonStyle::Quiet, add.clone()).size(Size::IconXs),
            ADD_PROVIDER
        ),
        Space::new().width(Fill),
        style::control(checked, ButtonStyle::Quiet)
            .icon(lucide::REFRESH_CW)
            .size(Size::Xs)
            .on_press_maybe(can_edit.then(|| if editor.use_remote {
                message(Message::RefreshRemote)
            } else {
                SettingsMessage::RefreshProviders
            })),
    ]
    .spacing(3)
    .align_y(Center)
    .padding([0, 16])
    .height(28);

    let mut list = column![];
    for catalog in catalogs {
        list = list
            .push(provider_row(
                catalog,
                selected_id == Some(&catalog.instance_id),
                can_edit,
                editor.project.as_deref(),
                cs,
            ))
            .push(separator());
    }
    let add_row = Pressable::new(
        container(
            row![
                lucide::PLUS.sized(15).color(cs.muted),
                text(ADD_PROVIDER).size(14).color(cs.muted)
            ]
            .spacing(11)
            .align_y(Center),
        )
        .height(Fill)
        .align_y(Center),
    )
    .width(Fill)
    .height(44)
    .padding([0, 16])
    .focusable(true)
    .disabled(add.is_none())
    .focus_style(list_button_style)
    .on_press_maybe(add);
    if !editor.use_remote {
        list = list.push(add_row);
    }
    let detail = selected.map_or_else(
        || {
            container(text("Waiting for provider status").size(14).color(cs.muted))
                .padding(16)
                .into()
        },
        |catalog| detail(catalog, editor, can_edit, preferences, device_favorites, cs),
    );
    let list_background = |theme: &iced::Theme| container::Style {
        background: Some(tokens(theme).palette.muted.scale_alpha(0.10).into()),
        ..Default::default()
    };
    let panes: Element<'_, SettingsMessage> = if content_width >= 768.0 {
        let height = (viewport_height - 176.0).clamp(512.0, 704.0);
        row![
            container(scrolling::vertical(list, |scroll| scroll.height(Fill)))
                .style(list_background)
                .height(Fill)
                .width(271),
            vertical_separator(),
            scrolling::vertical(detail, |scroll| scroll.id(DETAIL).height(Fill).width(Fill)),
        ]
        .height(height - 2.0)
        .width(Fill)
        .into()
    } else {
        column![
            container(list).style(list_background).width(Fill),
            separator(),
            detail,
        ]
        .width(Fill)
        .into()
    };
    container(column![toolbar, card(panes)].spacing(10))
        .id(navigation::row_id("Providers"))
        .width(Fill)
        .into()
}

pub(super) fn section<'a>(
    title: &'static str,
    content: impl Into<Element<'a, SettingsMessage>>,
) -> Element<'a, SettingsMessage> {
    let heading = container(text(title).size(16).font(font::semibold()))
        .padding([0, 16])
        .height(28)
        .align_y(Center);
    container(column![heading, card(content)].spacing(10))
        .id(navigation::row_id(title))
        .width(Fill)
        .into()
}

fn card<'a>(
    content: impl Into<Element<'a, SettingsMessage>>,
) -> iced::widget::Container<'a, SettingsMessage> {
    container(content)
        .width(Fill)
        .padding(1)
        .clip(true)
        .style(|theme| {
            let palette = tokens(theme).palette;
            container::Style {
                background: Some(palette.background.into()),
                border: iced::border::rounded(12.0).width(1).color(palette.border),
                ..Default::default()
            }
        })
}

fn provider_row<'a>(
    catalog: &'a ProviderCatalog,
    selected: bool,
    can_edit: bool,
    project: Option<&str>,
    cs: Colors,
) -> Element<'a, SettingsMessage> {
    let enabled = catalog.enabled_for(project);
    let foreground = if enabled { cs.text } else { cs.muted };
    let status = if !enabled {
        "Disabled"
    } else if catalog.available {
        "Available"
    } else if catalog.error.is_some() {
        if catalog.installed {
            "Unavailable"
        } else {
            "Not found"
        }
    } else {
        "Checking…"
    };
    let label = column![
        row![
            text(&catalog.display_name)
                .size(14)
                .font(font::medium())
                .color(foreground),
            version(catalog.runtime.version.as_deref(), cs),
        ]
        .spacing(6)
        .align_y(Center),
        text(status).size(12).color(cs.muted),
    ]
    .spacing(3)
    .width(Fill);
    let name = Pressable::new(
        row![
            brand::provider_icon(Some(catalog.driver), foreground, 16),
            label
        ]
        .spacing(11),
    )
    .width(Fill)
    .padding(Padding::ZERO.left(16).right(8).top(16).bottom(16))
    .focusable(true)
    .focus_style(list_button_style)
    .on_press(message(Message::Select(catalog.instance_id.clone())));
    let toggle = container(
        switch(enabled)
            .disabled(!can_edit)
            .on_toggle(move |enabled| {
                message(Message::Toggle(catalog.instance_id.clone(), enabled))
            }),
    )
    .padding(Padding::ZERO.right(16));
    container(row![name, toggle].align_y(Center))
        .width(Fill)
        .style(move |theme| container::Style {
            background: selected.then(|| tokens(theme).palette.muted.into()),
            ..Default::default()
        })
        .into()
}

fn list_button_style(theme: &iced::Theme, status: button::Status, focused: bool) -> button::Style {
    let palette = tokens(theme).palette;
    button::Style {
        background: (focused
            || matches!(status, button::Status::Hovered | button::Status::Pressed))
        .then(|| palette.muted.scale_alpha(0.45).into()),
        text_color: palette.foreground,
        ..Default::default()
    }
}

fn last_checked<'a>(catalogs: impl Iterator<Item = &'a ProviderCatalog>) -> String {
    let checked = catalogs
        .filter(|catalog| catalog.enabled)
        .filter_map(|catalog| OffsetDateTime::parse(&catalog.checked_at, &Rfc3339).ok())
        .max();
    let Some(checked) = checked else {
        return "Refresh provider status".into();
    };
    let minutes = (OffsetDateTime::now_utc() - checked).whole_minutes();
    if minutes < 1 {
        "Checked just now".into()
    } else if minutes < 60 {
        format!("Checked {minutes}m ago")
    } else {
        format!("Checked {}h ago", minutes / 60)
    }
}

fn version(version: Option<&str>, cs: Colors) -> Option<Element<'static, SettingsMessage>> {
    version.map(|version| {
        text(format!("v{version}"))
            .font(font::mono())
            .size(12)
            .color(cs.muted)
            .into()
    })
}

fn detail<'a>(
    catalog: &'a ProviderCatalog,
    editor: &'a Editor,
    can_edit: bool,
    preferences: &'a t3coder_core::environment::Preferences,
    device_favorites: &'a [ModelSelection],
    cs: Colors,
) -> Element<'a, SettingsMessage> {
    let saved = Draft::edit(catalog);
    let draft = editor
        .draft
        .as_ref()
        .filter(|draft| !draft.create && draft.id == saved.id);
    let values = draft.unwrap_or(&saved);
    let name = values.clone();
    let command = values.clone();
    let status = if !catalog.enabled_for(editor.project.as_deref()) {
        "Disabled"
    } else if catalog.available {
        "Available"
    } else {
        catalog.error.as_deref().unwrap_or("Checking…")
    };
    let command_label = if catalog.driver == ProviderDriver::Acp {
        "Command"
    } else {
        "Binary path"
    };
    let command_placeholder = match catalog.driver {
        ProviderDriver::Codex => "codex",
        ProviderDriver::Claude => "claude",
        ProviderDriver::OpenCode => "opencode",
        ProviderDriver::Pi => "pi",
        ProviderDriver::Acp => "",
    };
    let description = if catalog.driver == ProviderDriver::Acp {
        "Executable and arguments used to start the agent.".to_owned()
    } else {
        format!(
            "Path to the {} binary used by this instance.",
            catalog.driver.label()
        )
    };
    let changes = draft.filter(|draft| **draft != saved).map(|_| {
        row![
            Space::new().width(Fill),
            style::control("Cancel", ButtonStyle::Quiet)
                .on_press_maybe(can_edit.then_some(message(Message::Cancel))),
            style::control(
                if editor.pending.is_some() {
                    "Saving…"
                } else {
                    "Save changes"
                },
                ButtonStyle::Primary
            )
            .on_press_maybe(can_edit.then_some(message(Message::Save))),
        ]
        .spacing(8)
        .padding([8, 16])
    });
    let mut content = column![
        row![
            brand::provider_icon(Some(catalog.driver), cs.text, 16),
            text(&catalog.display_name).size(16).font(font::semibold()),
            Space::new().width(Fill),
            version(catalog.runtime.version.as_deref(), cs),
        ]
        .spacing(8)
        .align_y(Center)
        .padding([4, 16]),
        Space::new().height(10),
        detail_row("Status", Some(status.to_owned()), None, cs),
        editor.project.as_ref().map(|project| {
            let overridden = catalog.project_enabled.contains_key(project);
            detail_row(
                "Project setting",
                Some(
                    if overridden {
                        "Project override"
                    } else {
                        "Inherited from environment"
                    }
                    .into(),
                ),
                overridden.then(|| {
                    style::control("Use environment setting", ButtonStyle::Quiet)
                        .on_press_maybe(
                            can_edit
                                .then(|| message(Message::Inherit(catalog.instance_id.clone()))),
                        )
                        .into()
                }),
                cs,
            )
        }),
        separator(),
        detail_row(
            "Display name",
            None,
            Some(
                input(catalog.driver.label(), &values.display_name)
                    .on_input_maybe(can_edit.then_some(move |value| {
                        message(Message::Edit(Draft {
                            display_name: value,
                            ..name.clone()
                        }))
                    }))
                    .on_submit(message(Message::Save))
                    .width(224)
                    .padding([4, 8])
                    .into()
            ),
            cs,
        ),
        detail_heading("Runtime"),
        detail_row(
            command_label,
            Some(description),
            Some(
                input(command_placeholder, &values.command)
                    .on_input_maybe(can_edit.then_some(move |value| {
                        message(Message::Edit(Draft {
                            command: value,
                            ..command.clone()
                        }))
                    }))
                    .on_submit(message(Message::Save))
                    .width(224)
                    .padding([4, 8])
                    .into()
            ),
            cs,
        ),
        catalog
            .runtime
            .resolved_path
            .as_ref()
            .map(|path| detail_row("Detected CLI", Some(path.display().to_string()), None, cs)),
        changes,
    ];
    let prefs = preferences
        .provider_model_preferences
        .as_ref()
        .and_then(|prefs| prefs.get(&catalog.instance_id));
    content = content.push(detail_heading("Models"));
    let favorites = preferences.favorites.as_deref().unwrap_or(device_favorites);
    let mut models: Vec<_> = catalog.models.iter().collect();
    models.sort_by_key(|model| prefs.map(|prefs| prefs.position(&model.slug)));
    let ordered: Vec<_> = models.iter().map(|model| model.slug.clone()).collect();
    for (index, model) in models.into_iter().enumerate() {
        let id = &catalog.instance_id;
        let selection = ModelSelection {
            instance_id: id.clone(),
            model: model.slug.clone(),
        };
        let favorite = favorites.contains(&selection);
        let custom = catalog
            .custom_models
            .iter()
            .any(|custom| custom.slug() == model.slug);
        let visible = prefs.is_none_or(|prefs| prefs.visible(catalog, &model.slug));
        let button = |label, change: Change| {
            style::control(label, ButtonStyle::Quiet)
                .size(Size::Xs)
                .on_press_maybe(can_edit.then(|| message(Message::Apply(change))))
        };
        let reorder = |other| {
            let mut order = ordered.clone();
            order.swap(index, other);
            Change::Preferences(ModelPreferencesPatch {
                set_provider_model_order: Some(ModelOrder {
                    provider: id.clone(),
                    model_order: order,
                }),
                ..Default::default()
            })
        };
        let hide = Change::Preferences(ModelPreferencesPatch {
            set_models_hidden: vec![VisibilityChange {
                provider: id.clone(),
                model: model.slug.clone(),
                hidden: visible,
            }],
            ..Default::default()
        });
        let controls = row![
            (index > 0).then(|| button("↑", reorder(index - 1))),
            (index + 1 < ordered.len()).then(|| button("↓", reorder(index + 1))),
            button(
                if favorite { "Unfavorite" } else { "Favorite" },
                Change::Preferences(ModelPreferencesPatch::favorite(
                    &selection,
                    !favorite,
                    device_favorites
                ))
            ),
            if custom {
                button(
                    "Remove",
                    Change::Custom(id.clone(), model.slug.clone(), false),
                )
            } else {
                button(if visible { "Hide" } else { "Show" }, hide)
            },
        ]
        .align_y(Center);
        content = content.push(separator()).push(
            container(
                column![
                    text(&model.name).size(14),
                    (model.name != model.slug).then(|| text(&model.slug).size(12).color(cs.muted)),
                    (!model.reasoning_efforts.is_empty()).then(|| text(format!(
                        "Reasoning · {}",
                        model.reasoning_efforts.join(", ")
                    ))
                    .size(12)
                    .color(cs.muted)),
                    model
                        .supports_fast
                        .then(|| text("Fast mode").size(12).color(cs.muted)),
                    controls
                ]
                .spacing(3),
            )
            .padding([8, 16]),
        );
    }
    if catalog.driver != ProviderDriver::Acp {
        let slug = editor.model_input.trim();
        let add =
            can_edit && !slug.is_empty() && !catalog.models.iter().any(|model| model.slug == slug);
        content = content.push(
            container(
                row![
                    input("Custom model ID", &editor.model_input).on_input_maybe(
                        can_edit.then_some(|value| message(Message::ModelInput(value)))
                    ),
                    style::control("Add model", ButtonStyle::Quiet).on_press_maybe(add.then(
                        || message(Message::Apply(Change::Custom(
                            catalog.instance_id.clone(),
                            slug.into(),
                            true
                        )))
                    ))
                ]
                .spacing(8),
            )
            .padding([8, 16]),
        );
    }
    content.padding([16, 0]).width(Fill).into()
}

fn detail_heading(title: &'static str) -> Element<'static, SettingsMessage> {
    container(text(title).size(16).font(font::semibold()))
        .padding(Padding::ZERO.top(24).bottom(7).left(16).right(16))
        .into()
}

pub(super) fn detail_row<'a>(
    title: &'static str,
    description: Option<String>,
    control: Option<Element<'a, SettingsMessage>>,
    cs: Colors,
) -> Element<'a, SettingsMessage> {
    let label = column![
        text(title).size(14),
        description.map(|description| text(description).size(12).color(cs.muted)),
    ]
    .spacing(4)
    .width(Fill);
    container(row![label, control].spacing(16).align_y(Center))
        .id(navigation::row_id(title))
        .padding([12, 16])
        .width(Fill)
        .into()
}
