pub mod antigravity;
pub(super) mod claude;
mod connections;
pub use connections::Connection;
mod custom_model;
mod launch;
mod models;
mod quota;
pub mod remote;
mod ssh;

use std::io;

use ice::provider::{ProviderCatalog, ProviderDriver};
use ice::{
    orchestration::ModelSelection,
    provider::{ModelOrder, ModelPreferencesPatch},
};

use ice_ui::Element;
use ice_ui::{input::input, select::select};
use iced::{
    Center, Fill, Padding,
    widget::{
        Id, Space, button, column, container, operation, row, scrollable::AbsoluteOffset, text,
    },
};
use shadcn_iced::{
    button::Size, dialog::dialog, font, icon::lucide, primitive::Pressable, switch::switch, tokens,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{
    Action, Message as SettingsMessage, Settings, card, navigation, rem, separator, setting,
    text_sm, text_xs, ui_font_medium, ui_font_semibold, ui_text, vertical_separator,
};
use crate::{
    Context, brand, i18n, scrolling,
    style::{self, ButtonStyle, Colors},
};

const DETAIL: Id = Id::new("provider-details");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    id: String,
    driver: ProviderDriver,
    display_name: String,
    command: String,
    enabled: bool,
    create: bool,
    instance_settings: Option<ice::provider::instance::Settings>,
}

impl Draft {
    pub fn into_edit(self) -> (String, ice::provider::InstanceEdit) {
        (
            self.id.trim().to_owned(),
            ice::provider::InstanceEdit {
                driver: self.driver,
                display_name: self.display_name,
                command: self.command,
                enabled: self.enabled,
                create: self.create,
                instance_settings: self.instance_settings,
                custom_models: None,
            },
        )
    }
    fn edit(catalog: &ProviderCatalog) -> Self {
        Self {
            id: catalog.instance_id.clone(),
            driver: catalog.driver,
            display_name: catalog.display_name.clone(),
            command: catalog.command.clone().unwrap_or_default(),
            enabled: catalog.enabled,
            create: false,
            instance_settings: catalog
                .driver
                .has_launch_settings()
                .then(|| catalog.instance_settings.clone().unwrap_or_default()),
        }
    }

    fn new_provider() -> Self {
        Self {
            id: String::new(),
            driver: ProviderDriver::Acp,
            display_name: String::new(),
            command: String::new(),
            enabled: true,
            create: true,
            instance_settings: None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Message {
    Antigravity(antigravity::Message),
    Select(String),
    Pairing(String),
    ToggleSsh,
    SshHosts(Vec<String>),
    SshTarget(String),
    ConnectSsh,
    InstallSsh(uuid::Uuid),
    SshPaired(uuid::Uuid, Result<ice_ssh::Pairing<remote::Remote>, String>),
    CancelSsh,
    TunnelReady(u64, Result<remote::Remote, std::sync::Arc<io::Error>>),
    Connect,
    Disconnect(u64),
    Remote(Option<u64>),
    Reconnect(u64),
    #[cfg(windows)]
    Managed(remote::Remote),
    RefreshRemote,
    Paired(Result<remote::Remote, String>),
    Restored(Result<Vec<(uuid::Uuid, remote::Remote)>, String>),
    RemoteSnapshot(
        u64,
        Result<Box<remote::Snapshot>, std::sync::Arc<io::Error>>,
    ),
    Project(Option<String>),
    Inherit(String),
    ModelFilter(String),
    ModelInput(Option<String>),
    EditCustomModel(Option<custom_model::Draft>),
    CustomModel(custom_model::Message),
    BulkVisibility(ModelPreferencesPatch),
    ConfirmRemove(Option<String>),
    RemoveInstance(String),
    AccentPicker,
    MoveModel {
        provider: String,
        order: std::sync::Arc<[String]>,
        index: usize,
        other: usize,
    },
    Apply(Change),
    HoldModel(String, models::Group, Change),
    Edit(Draft),
    AddProvider,
    Toggle(String, bool),
    Save,
    Saved(Option<uuid::Uuid>, Result<(), String>),
    Cancel,
}

#[derive(Clone, Debug)]
pub enum Change {
    Preferences(ModelPreferencesPatch),
    Custom(String, String, bool),
    Configure(Draft),
    InstallClaudeRuntime(String),
    UpdateCustom(String, String, String, Option<serde_json::Value>),
    RemoveInstance(String),
    Toggle(String, bool),
    Project(String, String, Option<bool>),
}

impl Change {
    fn instance(&self) -> Option<&str> {
        match self {
            Self::Configure(draft) => Some(&draft.id),
            Self::InstallClaudeRuntime(id)
            | Self::Toggle(id, _)
            | Self::Custom(id, ..)
            | Self::UpdateCustom(id, ..)
            | Self::RemoveInstance(id)
            | Self::Project(_, id, _) => Some(id),
            Self::Preferences(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProviderState<'a> {
    Disabled,
    Checking,
    Available,
    Unavailable(&'a str),
}

impl ProviderState<'_> {
    fn switch_on(self) -> bool {
        matches!(self, Self::Checking | Self::Available)
    }
}

#[derive(Default)]
pub(super) struct Editor {
    antigravity: antigravity::Editor,
    project: Option<String>,
    model_filter: String,
    model_input: Option<String>,
    custom_model: Option<custom_model::Draft>,
    confirm_remove: Option<String>,
    held_groups: std::collections::BTreeMap<String, models::Group>,
    accent_open: bool,
    pairing: String,
    ssh_open: bool,
    ssh_target: String,
    ssh_hosts: Vec<String>,
    pub(super) ssh: ssh::State,
    connecting: bool,
    connections: connections::Connections,
    selected: Option<String>,
    draft: Option<Draft>,
    pending: std::collections::BTreeMap<uuid::Uuid, Change>,
}

impl Editor {
    pub(super) fn clear_held_models(&mut self) {
        self.held_groups.clear();
        self.custom_model = None;
        self.confirm_remove = None;
        self.antigravity.dismiss();
    }

    pub(super) fn dismiss(&mut self) -> bool {
        if self.is_adding() {
            self.draft = None;
            return true;
        }
        if self.antigravity.dismiss() {
            return true;
        }
        if self.confirm_remove.take().is_some() {
            return true;
        }
        if self.custom_model.take().is_some() {
            return true;
        }
        if self.model_input.take().is_some() {
            return true;
        }
        false
    }

    fn busy(&self, id: Option<&str>) -> bool {
        self.pending.values().any(|change| change.instance() == id)
    }

    fn provider_state<'a>(&self, catalog: &'a ProviderCatalog) -> ProviderState<'a> {
        let enabled = self
            .pending
            .values()
            .find_map(|change| match change {
                Change::Toggle(id, enabled) if id == &catalog.instance_id => Some(
                    self.project
                        .as_ref()
                        .and_then(|project| catalog.project_enabled.get(project))
                        .copied()
                        .unwrap_or(*enabled),
                ),
                Change::Project(project, id, enabled)
                    if id == &catalog.instance_id && self.project.as_ref() == Some(project) =>
                {
                    Some(enabled.unwrap_or(catalog.enabled))
                }
                _ => None,
            })
            .unwrap_or_else(|| catalog.enabled_for(self.project.as_deref()));

        // Keep failed providers configured so a later probe can recover them.
        if !enabled {
            ProviderState::Disabled
        } else if catalog.available {
            ProviderState::Available
        } else if let Some(error) = &catalog.error {
            ProviderState::Unavailable(error)
        } else {
            ProviderState::Checking
        }
    }

    pub(super) fn connection(&self) -> Element<'_, SettingsMessage> {
        let t = i18n::providers();
        let mut rows = column![];
        for (&id, connection) in &self.connections.entries {
            let label = if let Some(failure) = &connection.ssh_error {
                format!("{} · {}", connection.remote.host(), failure.message)
            } else {
                match &connection.snapshot {
                    Some(snapshot) if connection.remote.ssh_target().is_some() => {
                        format!("{} · {}", snapshot.label, connection.remote.host())
                    }
                    Some(snapshot) => snapshot.label.clone(),
                    None if connection.retries > 0 => {
                        format!("{} · {}", connection.remote.host(), t.retrying_connection)
                    }
                    None => format!("{} · {}", connection.remote.host(), t.connecting),
                }
            };
            rows = rows
                .push(setting(
                    t.remote_environment,
                    label,
                    style::control(t.disconnect, ButtonStyle::Quiet).on_press_maybe(
                        self.pending
                            .is_empty()
                            .then(|| message(Message::Disconnect(id))),
                    ),
                ))
                .push(separator());
        }

        let ssh_busy = self.ssh.busy();
        let mode = |label: &'static str, ssh: bool| {
            let selected = self.ssh_open == ssh;
            let variant = if selected {
                ButtonStyle::Plain
            } else {
                ButtonStyle::Quiet
            };
            let button = style::control(label, variant)
                .size(Size::Xs)
                .text_size(text_xs())
                .height(rem(1.5))
                .on_press_maybe(
                    (!selected && !ssh_busy && !self.connecting)
                        .then(|| message(Message::ToggleSsh)),
                );
            container(button).style(move |theme| ice_ui::segmented_item(theme, selected, false))
        };
        rows = rows.push(setting(
            t.remote_environment,
            if self.ssh_open {
                t.ssh_desc
            } else {
                t.connect_pairing_desc
            },
            container(row![mode(t.pairing_url_placeholder, false), mode("SSH", true)].spacing(2))
                .padding(2)
                .style(ice_ui::segmented_track),
        ));

        // Match the small host selector. The input has a fixed 20 px line box.
        let height = rem(1.75).max(22.0);
        let action = |label: &'static str| {
            style::control(label, ButtonStyle::Outline)
                .size(Size::Xs)
                .text_size(text_sm())
                .height(height)
        };
        let mut controls = row![].spacing(rem(0.5)).align_y(Center);
        let field = if self.ssh_open {
            if !self.ssh_hosts.is_empty() {
                controls = controls.push(
                    select(None, |value: String| message(Message::SshTarget(value)))
                        .options(self.ssh_hosts.clone())
                        .placeholder(t.ssh_aliases)
                        .width(rem(8.0))
                        .disabled(ssh_busy),
                );
            }
            input(t.ssh_target, &self.ssh_target)
                .on_input(|value| message(Message::SshTarget(value)))
                .on_submit(message(Message::ConnectSsh))
        } else {
            input(t.pairing_url_placeholder, &self.pairing)
                .secure(true)
                .on_input(|value| message(Message::Pairing(value)))
        };
        controls = controls.push(
            field
                .width(Fill)
                .padding([(height - 20.0) / 2.0, rem(0.625)]),
        );
        if ssh_busy {
            controls = controls
                .push(ui_text(self.ssh.status()).size(text_xs()))
                .push(action(i18n::common().cancel).on_press(message(Message::CancelSsh)));
        } else {
            let connect = if self.ssh_open {
                (!self.ssh_target.trim().is_empty()).then(|| message(Message::ConnectSsh))
            } else {
                (!self.connecting && !self.pairing.is_empty()).then(|| message(Message::Connect))
            };
            let label = if self.connecting {
                t.connecting
            } else {
                t.connect
            };
            controls = controls.push(
                action(label)
                    .disabled(connect.is_none())
                    .on_press_maybe(connect),
            );
        }
        rows.push(container(controls).padding(Padding::from([0.0, rem(1.0)]).bottom(rem(0.75))))
            .into()
    }

    fn select_environment(&mut self, remote: Option<u64>) {
        self.antigravity = Default::default();
        self.connections.active = remote;
        if let Some(snapshot) = self.connections.snapshot() {
            self.antigravity.sync(&snapshot.providers);
        }
        self.project = None;
        self.selected = None;
        self.draft = None;
        self.model_input = None;
        self.custom_model = None;
        self.confirm_remove = None;
        self.held_groups.clear();
        self.accent_open = false;
        self.model_filter.clear();
    }

    fn save(&mut self, change: Change) -> Action {
        if self.busy(change.instance()) {
            return Action::None;
        }
        let ticket = uuid::Uuid::new_v4();
        self.pending.insert(ticket, change.clone());
        if self.connections.active.is_none() {
            return Action::ConfigureProvider(change, Some(ticket));
        }
        let snapshot = self.connections.snapshot();
        enum Request {
            Project(String, String, Option<bool>),
            Settings(serde_json::Value),
        }
        let patch = match change {
            Change::Project(project, id, enabled)
                if snapshot.is_some_and(|s| s.project_provider_mutation) =>
            {
                Ok(Request::Settings(
                    serde_json::json!({"patch": {}, "projectProviderMutation":{"projectId":project,"instanceId":id,"enabled":enabled}}),
                ))
            }
            Change::Project(project, id, enabled) => Ok(Request::Project(project, id, enabled)),
            other => snapshot
                .ok_or_else(|| io::Error::other("Remote environment is unavailable"))
                .and_then(|snapshot| remote::patch(snapshot, other))
                .map(Request::Settings),
        };
        let remote = self.connections.remote().cloned();
        Action::Task(iced::Task::perform(
            async move {
                let remote =
                    remote.ok_or_else(|| io::Error::other("Remote environment disconnected"))?;
                match patch? {
                    Request::Settings(payload) => {
                        remote.call("server.updateSettings", payload).await
                    }
                    Request::Project(project, id, enabled) => {
                        remote.set_project_provider(project, id, enabled).await
                    }
                }
            },
            move |result| {
                message(Message::Saved(
                    Some(ticket),
                    result.map_err(|e| e.to_string()),
                ))
            },
        ))
    }

    fn is_adding(&self) -> bool {
        self.draft.as_ref().is_some_and(|draft| draft.create)
    }

    pub(super) fn overlay<'a>(
        &self,
        base: Element<'a, SettingsMessage>,
    ) -> Element<'a, SettingsMessage> {
        if self.antigravity.has_confirmation() {
            return self.antigravity.confirmation_dialog(base);
        }
        let Some(draft) = self.draft.as_ref().filter(|draft| draft.create) else {
            return base;
        };
        let t = i18n::providers();
        let common = i18n::common();
        let saving = self.busy(Some(&draft.id));
        let discover = draft.driver.has_launch_settings();
        let can_save = !saving
            && !draft.id.trim().is_empty()
            && (discover || !draft.enabled || !draft.command.trim().is_empty());
        let provider = draft.clone();
        let id = draft.clone();
        let name = draft.clone();
        let command = draft.clone();
        let activation = draft.clone();
        dialog(base, true)
            .title(t.add_provider)
            .width(480.0)
            .on_close(message(Message::Cancel))
            .content(column![
                setting(
                    t.provider_title,
                    t.provider_driver_desc,
                    select(Some(draft.driver), move |driver| {
                        let mut draft = provider.clone();
                        draft.driver = driver;
                        draft.instance_settings =
                            driver.has_launch_settings().then(Default::default);
                        message(Message::Edit(draft))
                    })
                    .option(ProviderDriver::Acp, ProviderDriver::Acp.label())
                    .option(
                        ProviderDriver::Antigravity,
                        ProviderDriver::Antigravity.label(),
                    )
                    .option(ProviderDriver::Claude, ProviderDriver::Claude.label())
                    .option(ProviderDriver::OpenCode, ProviderDriver::OpenCode.label())
                    .option(ProviderDriver::Pi, ProviderDriver::Pi.label())
                    .disabled(saving),
                ),
                (draft.driver == ProviderDriver::Antigravity)
                    .then(|| antigravity::auth_selector(draft, !saving)),
                setting(
                    t.provider_id_title,
                    t.provider_id_desc,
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
                    t.display_name_title,
                    t.display_name_desc,
                    input(draft.driver.label(), &draft.display_name).on_input_maybe(
                        (!saving).then_some(move |value| {
                            message(Message::Edit(Draft {
                                display_name: value,
                                ..name.clone()
                            }))
                        })
                    ),
                ),
                setting(
                    if discover {
                        t.binary_path_title
                    } else {
                        t.command_title
                    },
                    if discover {
                        t.binary_discover_desc
                    } else {
                        t.command_desc
                    },
                    input("", &draft.command).on_input_maybe((!saving).then_some(move |value| {
                        message(Message::Edit(Draft {
                            command: value,
                            ..command.clone()
                        }))
                    })),
                ),
                setting(
                    common.enabled,
                    t.enabled_desc,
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
                    style::control(common.cancel, ButtonStyle::Outline)
                        .on_press_maybe((!saving).then_some(message(Message::Cancel))),
                    style::control(
                        if saving {
                            common.saving
                        } else {
                            t.add_provider
                        },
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
    pub fn remote_selected(&self) -> bool {
        self.active_connection().is_some()
    }

    pub fn sync_local_providers(&mut self, providers: &ice::provider::ProviderCatalogs) {
        if !self.remote_selected() {
            self.provider_editor.antigravity.sync(providers);
        }
    }

    pub(super) fn update_provider(&mut self, event: Message) -> Action {
        let editor = &mut self.provider_editor;
        match event {
            Message::Antigravity(event) => {
                return match editor.antigravity.update(
                    event,
                    editor.connections.active.is_some(),
                    editor.connections.remote(),
                ) {
                    Ok(action) => action,
                    Err(error) => {
                        self.set_error(error.to_string());
                        Action::None
                    }
                };
            }
            Message::RemoteSnapshot(id, result) => match editor.receive(id, result) {
                Ok(action) => return action,
                Err(error) => self.set_error(error),
            },
            Message::Reconnect(id) => return editor.reconnect(id),
            Message::TunnelReady(id, result) => match editor.tunnel_ready(id, result) {
                Ok(action) => return action,
                Err(error) => self.set_error(error),
            },
            Message::ToggleSsh if editor.ssh.busy() || editor.connecting => {}
            Message::ToggleSsh => {
                editor.ssh_open = !editor.ssh_open;
                if editor.ssh_open {
                    return Action::Task(iced::Task::perform(
                        async { tokio::task::spawn_blocking(ice_ssh::discover).await },
                        |hosts| message(Message::SshHosts(hosts.unwrap_or_default())),
                    ));
                }
            }
            Message::SshHosts(mut hosts) => {
                let connected = editor
                    .connections
                    .entries
                    .values()
                    .filter(|connection| connection.online)
                    .filter_map(|connection| connection.remote.ssh_target())
                    .map(ToString::to_string)
                    .collect::<std::collections::BTreeSet<_>>();
                hosts.retain(|host| !connected.contains(host));
                editor.ssh_hosts = hosts;
            }
            Message::SshTarget(value) => {
                if !editor.ssh.busy() {
                    editor.ssh_target = value;
                }
            }
            Message::CancelSsh => {
                editor.ssh = ssh::State::Idle;
            }
            Message::InstallSsh(id) => return editor.ssh.confirm(id),
            Message::ConnectSsh if editor.ssh_open && !editor.ssh.busy() && !editor.connecting => {
                let target = match editor.ssh_target.parse::<ice_ssh::Target>() {
                    Ok(target) => target,
                    Err(error) => {
                        self.set_error(error.to_string());
                        return Action::None;
                    }
                };
                if let Some((&id, _)) = editor.connections.entries.iter().find(|(_, connection)| {
                    connection.online && connection.remote.ssh_target() == Some(&target)
                }) {
                    self.select_connection(Some(id));
                    return Action::None;
                }
                return editor.ssh.start(target);
            }
            Message::ConnectSsh => {}
            Message::SshPaired(attempt, result) => {
                if let Some(result) = editor.ssh.finish(attempt, result) {
                    return self.update_provider(Message::Paired(result));
                }
            }
            #[cfg(windows)]
            Message::Managed(remote) => {
                if self
                    .sharing
                    .remote
                    .as_ref()
                    .is_some_and(|current| current.same_session(&remote))
                {
                    return Action::Task(editor.attach(remote, connections::Source::Managed));
                }
            }
            Message::Paired(result) => {
                editor.connecting = false;
                match result {
                    Ok(remote) => {
                        if remote.ssh_target().is_some() {
                            editor.ssh_open = false;
                            editor.ssh_target.clear();
                        }
                        return Action::Task(editor.attach(remote, connections::Source::Manual));
                    }
                    Err(error) => self.set_error(error),
                }
            }
            Message::Restored(result) => match result {
                Ok(remotes) => {
                    let local = editor.connections.local;
                    return Action::Task(iced::Task::batch(remotes.into_iter().filter_map(
                        |(id, remote)| {
                            (Some(id) != local)
                                .then(|| editor.attach(remote, connections::Source::Restored(id)))
                        },
                    )));
                }
                Err(error) => self.set_error(error),
            },
            Message::Saved(ticket, result) => {
                let pending = ticket.and_then(|ticket| editor.pending.remove(&ticket));
                match (pending, result) {
                    (Some(Change::Configure(draft)), Ok(()))
                        if editor.draft.as_ref().is_some_and(|d| d.id == draft.id) =>
                    {
                        editor.selected = Some(draft.id.trim().to_owned());
                        editor.draft = None;
                    }
                    (Some(Change::Toggle(id, enabled)), Ok(())) => {
                        if let Some(draft) = editor.draft.as_mut().filter(|draft| draft.id == id) {
                            draft.enabled = enabled;
                        }
                    }
                    (_, Err(error)) => self.set_error(error),
                    (Some(Change::UpdateCustom(id, ..)), Ok(()))
                        if editor.selected.as_ref() == Some(&id) || editor.selected.is_none() =>
                    {
                        editor.custom_model = None
                    }
                    (Some(Change::RemoveInstance(id)), Ok(())) => {
                        if editor.selected.as_deref() == Some(id.as_str()) {
                            editor.selected = None;
                        }
                        if editor.draft.as_ref().is_some_and(|draft| draft.id == id) {
                            editor.draft = None;
                        }
                        editor.confirm_remove = None;
                        editor.custom_model = None;
                        editor.held_groups.clear();
                    }
                    (Some(Change::Custom(id, slug, false)), Ok(()))
                        if editor.selected.as_ref() == Some(&id) || editor.selected.is_none() =>
                    {
                        if editor
                            .custom_model
                            .as_ref()
                            .is_some_and(|draft| draft.slug == slug)
                        {
                            editor.custom_model = None;
                        }
                    }
                    (Some(Change::Custom(id, _, true)), Ok(()))
                        if editor.selected.as_ref() == Some(&id) || editor.selected.is_none() =>
                    {
                        editor.model_input = None
                    }
                    (_, Ok(())) => {}
                }
            }
            Message::Remote(_) | Message::Disconnect(_) if !editor.pending.is_empty() => {}
            Message::Connect if !editor.connecting => {
                editor.connecting = true;
                let link = std::mem::take(&mut editor.pairing);
                return Action::Task(iced::Task::perform(remote::Remote::pair(link), |result| {
                    SettingsMessage::Provider(Message::Paired(result.map_err(|e| e.to_string())))
                }));
            }
            Message::Connect => {}
            Message::Pairing(value) => editor.pairing = value,
            Message::Disconnect(id) => {
                if let Err(error) = editor.disconnect(id) {
                    self.set_error(format!(
                        "{} ({error})",
                        i18n::providers().forget_connection_failed
                    ));
                }
            }
            Message::Remote(remote) => {
                self.select_connection(remote);
            }
            Message::RefreshRemote => {
                if let Some(remote) = editor.connections.remote().cloned() {
                    return Action::Task(iced::Task::perform(
                        async move {
                            remote
                                .call("server.refreshProviders", serde_json::json!({}))
                                .await
                        },
                        |result| {
                            SettingsMessage::Provider(Message::Saved(
                                None,
                                result.map_err(|e| e.to_string()),
                            ))
                        },
                    ));
                }
            }
            Message::ModelFilter(value) => editor.model_filter = value,
            Message::MoveModel {
                provider,
                order,
                index,
                other,
            } => {
                let mut order = order.to_vec();
                order.swap(index, other);
                return editor.save(Change::Preferences(ModelPreferencesPatch {
                    set_provider_model_order: Some(ModelOrder {
                        provider,
                        model_order: order,
                    }),
                    ..Default::default()
                }));
            }
            Message::EditCustomModel(draft) => editor.custom_model = draft,
            Message::CustomModel(event) => match event {
                custom_model::Message::Cancel => editor.custom_model = None,
                custom_model::Message::Save(provider_id) => {
                    if let Some(draft) = editor.custom_model.as_mut() {
                        match draft.validate() {
                            Ok(()) => {
                                let slug = draft.slug.clone();
                                let name = draft.name.clone();
                                let capabilities = draft.to_capabilities();
                                return editor.save(Change::UpdateCustom(
                                    provider_id,
                                    slug,
                                    name,
                                    capabilities,
                                ));
                            }
                            Err(problem) => {
                                draft.error = Some(problem);
                            }
                        }
                    }
                }
                other => {
                    if let Some(draft) = editor.custom_model.as_mut() {
                        draft.update(other);
                    }
                }
            },
            Message::BulkVisibility(patch) => {
                editor.held_groups.clear();
                return editor.save(Change::Preferences(patch));
            }
            Message::ConfirmRemove(id) => editor.confirm_remove = id,
            Message::RemoveInstance(id) => {
                editor.confirm_remove = None;
                return editor.save(Change::RemoveInstance(id));
            }
            Message::AccentPicker => editor.accent_open = !editor.accent_open,
            Message::ModelInput(input) => editor.model_input = input,
            Message::Apply(change) => {
                return editor.save(change);
            }
            Message::HoldModel(slug, group, change) => {
                editor.held_groups.entry(slug).or_insert(group);
                return editor.save(change);
            }
            Message::Select(id) => {
                if editor.selected.as_deref() != Some(&id) {
                    editor.custom_model = None;
                    editor.confirm_remove = None;
                    editor.antigravity.dismiss();
                    editor.held_groups.clear();
                    editor.accent_open = false;
                    editor.model_filter.clear();
                    editor.model_input = None;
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
            Message::AddProvider => editor.draft = Some(Draft::new_provider()),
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
                    if let Some(settings) = &draft.instance_settings
                        && let Err(error) = settings.validate()
                    {
                        self.set_error(error.to_string());
                        return Action::None;
                    }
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
    backend: &Context<'_>,
    cs: Colors,
) -> Element<'static, SettingsMessage> {
    let t = i18n::providers();
    let st = i18n::settings();
    let environment = backend.environment.map_or_else(
        || st.local_environment.into(),
        |session| session.name.clone(),
    );
    let mut scopes = vec![Scope {
        project: None,
        label: st.all_projects.into(),
    }];
    let mut projects: Vec<_> = if editor.connections.active.is_some() {
        editor
            .connections
            .snapshot()
            .into_iter()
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
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Target(Option<u64>, String);
    impl std::fmt::Display for Target {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.1)
        }
    }
    let mut environments = vec![Target(None, environment.clone())];
    for (&id, connection) in &editor.connections.entries {
        environments.push(Target(
            Some(id),
            connection
                .snapshot
                .as_ref()
                .map_or_else(|| t.connecting.into(), |s| s.label.clone()),
        ));
    }
    let target = environments
        .iter()
        .find(|e| e.0 == editor.connections.active)
        .cloned();
    let selected = scopes
        .iter()
        .find(|scope| scope.project == editor.project)
        .cloned();
    container(
        row![
            ui_text(t.applying_settings_for)
                .size(text_sm())
                .color(cs.muted),
            select(selected, |scope: Scope| message(Message::Project(
                scope.project
            )))
            .options(scopes),
            ui_text(t.scope_on).size(text_sm()).color(cs.muted),
            if environments.len() > 1 {
                Element::from(
                    select(target, |scope: Target| message(Message::Remote(scope.0)))
                        .options(environments),
                )
            } else {
                scope_label(ui_text(environment).size(text_sm()))
            }
        ]
        .spacing(6)
        .align_y(Center),
    )
    .padding([0.0, rem(1.0)])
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
    backend: &Context<'a>,
    cs: Colors,
    content_width: f32,
    viewport_height: f32,
) -> Element<'a, SettingsMessage> {
    let t = i18n::providers();
    let (catalogs, preferences) = if editor.connections.active.is_some() {
        let Some(state) = editor.connections.snapshot() else {
            return ui_text(t.waiting_remote_env).size(text_sm()).into();
        };
        (Some(&state.providers), &state.preferences)
    } else {
        (
            backend.providers,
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
        ProviderDriver::Antigravity => 5,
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
    let can_edit = if editor.connections.active.is_some() {
        editor.connections.remote().is_some()
    } else {
        backend.environment.is_some()
    };
    let add = can_edit.then_some(message(Message::AddProvider));
    let checked = last_checked(catalogs.iter().copied());
    let toolbar = row![
        ui_text(i18n::settings().page_providers)
            .size(rem(1.0))
            .font(ui_font_semibold()),
        ice_ui::tooltip::tooltip(
            style::icon_control(lucide::PLUS, ButtonStyle::Quiet, add.clone()).size(Size::IconXs),
            t.add_provider
        ),
        Space::new().width(Fill),
        style::control(checked, ButtonStyle::Quiet)
            .icon(lucide::REFRESH_CW)
            .size(Size::Xs)
            .on_press_maybe(can_edit.then(|| if editor.connections.active.is_some() {
                message(Message::RefreshRemote)
            } else {
                SettingsMessage::RefreshProviders
            })),
    ]
    .spacing(3)
    .align_y(Center)
    .padding([0.0, rem(1.0)])
    .height(rem(1.75).max(Size::IconXs.height()));

    let mut list = column![];
    for catalog in catalogs {
        list = list
            .push(provider_row(
                catalog,
                selected_id == Some(&catalog.instance_id),
                can_edit && !editor.busy(Some(&catalog.instance_id)),
                editor.provider_state(catalog),
                editor
                    .project
                    .as_ref()
                    .is_some_and(|project| catalog.project_enabled.contains_key(project)),
                cs,
            ))
            .push(separator());
    }
    let add_row = Pressable::new(
        container(
            row![
                lucide::PLUS.sized(15).color(cs.muted),
                ui_text(t.add_provider).size(text_sm()).color(cs.muted)
            ]
            .spacing(rem(0.6875))
            .align_y(Center),
        )
        .height(Fill)
        .align_y(Center),
    )
    .width(Fill)
    .height(rem(2.75))
    .padding([0.0, rem(1.0)])
    .focusable(true)
    .disabled(add.is_none())
    .focus_style(list_button_style)
    .on_press_maybe(add);
    if editor.connections.active.is_none() {
        list = list.push(add_row);
    }
    let (detail, changes) = selected.map_or_else(
        || {
            (
                container(
                    ui_text(t.waiting_provider_status)
                        .size(text_sm())
                        .color(cs.muted),
                )
                .padding(16)
                .into(),
                None,
            )
        },
        |catalog| {
            detail(
                catalog,
                editor,
                can_edit && !editor.busy(Some(&catalog.instance_id)),
                preferences,
                device_favorites,
                cs,
            )
        },
    );
    let list_background = |theme: &iced::Theme| container::Style {
        background: Some(tokens(theme).palette.muted.scale_alpha(0.10).into()),
        ..Default::default()
    };
    let panes: Element<'_, SettingsMessage> = if content_width >= rem(48.0) {
        let height = (viewport_height - rem(11.0)).clamp(rem(32.0), rem(44.0));
        let mut right_pane = column![scrolling::vertical(detail, |scroll| {
            scroll.id(DETAIL).height(Fill).width(Fill)
        })]
        .width(Fill)
        .height(Fill);
        if let Some(changes) = changes {
            right_pane = right_pane.push(separator()).push(changes);
        }
        row![
            container(scrolling::vertical(list, |scroll| scroll.height(Fill)))
                .style(list_background)
                .height(Fill)
                .width(rem(17.0) - 1.0),
            vertical_separator(),
            right_pane,
        ]
        .height(height - 2.0)
        .width(Fill)
        .into()
    } else {
        let mut stacked = column![
            container(list).style(list_background).width(Fill),
            separator(),
            detail,
        ]
        .width(Fill);
        if let Some(changes) = changes {
            stacked = stacked.push(separator()).push(changes);
        }
        stacked.into()
    };
    container(column![toolbar, card(panes)].spacing(rem(0.625)))
        .id(navigation::row_id("Providers"))
        .width(Fill)
        .into()
}

fn provider_row<'a>(
    catalog: &'a ProviderCatalog,
    selected: bool,
    can_edit: bool,
    state: ProviderState<'a>,
    project_override: bool,
    cs: Colors,
) -> Element<'a, SettingsMessage> {
    let t = i18n::providers();
    let common = i18n::common();
    let foreground = if state.switch_on() { cs.text } else { cs.muted };
    let available_status = available_status(catalog);
    let needs_sign_in = catalog.driver == ProviderDriver::Antigravity
        && catalog.runtime.auth == ice::provider::AuthStatus::Unauthenticated
        && catalog.instance_settings.as_ref().is_some_and(|settings| {
            settings.antigravity_auth == ice::provider::instance::AntigravityAuth::GoogleAccount
        });
    let (status, dot_color) = match state {
        ProviderState::Disabled => (common.disabled, cs.muted.scale_alpha(0.45)),
        ProviderState::Available => (available_status.as_str(), cs.success),
        _ if needs_sign_in => (t.status_sign_in_required, cs.accent),
        ProviderState::Unavailable(_) if catalog.installed => (t.status_unavailable, cs.danger),
        ProviderState::Unavailable(_) => (t.status_not_found, cs.danger),
        ProviderState::Checking => (t.status_checking, cs.accent),
    };
    let status_dot = container(Space::new().width(6).height(6)).style(move |_| container::Style {
        background: Some(dot_color.into()),
        border: iced::border::rounded(3.0),
        ..Default::default()
    });
    let status_line = row![
        status_dot,
        container(
            ui_text(status.to_owned())
                .size(text_xs())
                .color(cs.muted)
                .wrapping(text::Wrapping::None)
        )
        .clip(true),
        project_override.then(|| ui_text(t.override_badge)
            .size(text_xs())
            .color(cs.accent)
            .wrapping(text::Wrapping::None)),
    ]
    .spacing(5)
    .align_y(Center);
    let label = column![
        row![
            container(
                ui_text(&catalog.display_name)
                    .size(text_sm())
                    .font(ui_font_medium())
                    .color(foreground)
                    .wrapping(text::Wrapping::None)
            )
            .clip(true),
            version(catalog.runtime.version.as_deref(), cs),
        ]
        .spacing(6)
        .align_y(Center),
        status_line,
    ]
    .spacing(3)
    .width(Fill);
    let name = Pressable::new(
        row![
            brand::provider_icon(
                Some(catalog.driver),
                launch::accent(catalog, foreground),
                16
            ),
            label
        ]
        .spacing(rem(0.6875))
        .align_y(Center),
    )
    .width(Fill)
    .padding(
        Padding::ZERO
            .left(rem(1.0))
            .right(rem(0.5))
            .top(rem(0.875))
            .bottom(rem(0.875)),
    )
    .focusable(true)
    .focus_style(list_button_style)
    .on_press(message(Message::Select(catalog.instance_id.clone())));
    let toggle = switch(state.switch_on());
    let toggle: Element<'_, SettingsMessage> = match state {
        ProviderState::Unavailable(_) => {
            ice_ui::tooltip::tooltip(toggle.disabled(true), t.check_failed_hint).into()
        }
        _ => toggle
            .disabled(!can_edit)
            .on_toggle(move |enabled| {
                message(Message::Toggle(catalog.instance_id.clone(), enabled))
            })
            .into(),
    };
    let toggle = container(toggle).padding(Padding::ZERO.right(rem(1.0)));
    container(row![name, toggle].align_y(Center))
        .width(Fill)
        .style(move |theme| container::Style {
            background: selected.then(|| {
                let palette = tokens(theme).palette;
                if theme.extended_palette().is_dark {
                    palette.accent.scale_alpha(0.55).into()
                } else {
                    palette.muted.into()
                }
            }),
            ..Default::default()
        })
        .into()
}

fn list_button_style(theme: &iced::Theme, status: button::Status, focused: bool) -> button::Style {
    let palette = tokens(theme).palette;
    button::Style {
        background: (focused
            || matches!(status, button::Status::Hovered | button::Status::Pressed))
        .then(|| palette.muted.scale_alpha(0.35).into()),
        text_color: palette.foreground,
        ..Default::default()
    }
}

fn last_checked<'a>(catalogs: impl Iterator<Item = &'a ProviderCatalog>) -> String {
    let locale = i18n::current();
    let checked = catalogs
        .filter(|catalog| catalog.enabled)
        .filter_map(|catalog| OffsetDateTime::parse(&catalog.checked_at, &Rfc3339).ok())
        .max();
    let Some(checked) = checked else {
        return locale.providers().refresh_provider_status.into();
    };
    let minutes = (OffsetDateTime::now_utc() - checked).whole_minutes();
    locale.checked_ago(minutes)
}

fn available_status(catalog: &ProviderCatalog) -> String {
    let locale = i18n::current();
    let t = locale.providers();
    if catalog.runtime.auth == ice::provider::AuthStatus::Authenticated {
        catalog.runtime.auth_label.as_ref().map_or_else(
            || t.status_authenticated.into(),
            |label| locale.authenticated_with(label),
        )
    } else {
        t.status_available.into()
    }
}

fn version(version: Option<&str>, cs: Colors) -> Option<Element<'static, SettingsMessage>> {
    version.map(|version| {
        text(format!("v{version}"))
            .font(font::mono())
            .size(text_xs())
            .color(cs.muted)
            .wrapping(text::Wrapping::None)
            .into()
    })
}

fn detail<'a>(
    catalog: &'a ProviderCatalog,
    editor: &'a Editor,
    can_edit: bool,
    preferences: &'a ice::environment::Preferences,
    device_favorites: &'a [ModelSelection],
    cs: Colors,
) -> (
    Element<'a, SettingsMessage>,
    Option<Element<'a, SettingsMessage>>,
) {
    let locale = i18n::current();
    let t = locale.providers();
    let common = locale.common();
    let saved = Draft::edit(catalog);
    let draft = editor
        .draft
        .as_ref()
        .filter(|draft| !draft.create && draft.id == saved.id);
    let values = draft.unwrap_or(&saved);
    let name = values.clone();
    let command = values.clone();
    let available_status = available_status(catalog);
    let state = editor.provider_state(catalog);
    let status = match state {
        ProviderState::Disabled => common.disabled,
        ProviderState::Checking => t.status_checking,
        ProviderState::Available => &available_status,
        ProviderState::Unavailable(error) => error,
    };
    let setup = status
        .strip_prefix(ice::provider::claude::SETUP_REQUIRED)
        .filter(|_| catalog.driver == ProviderDriver::Claude);
    let setup_button: Option<Element<'_, SettingsMessage>> = setup.map(|reason| {
        style::control(
            if reason.trim().is_empty() {
                t.install_runtime
            } else {
                common.retry
            },
            ButtonStyle::Quiet,
        )
        .on_press_maybe(can_edit.then(|| {
            message(Message::Apply(Change::InstallClaudeRuntime(
                catalog.instance_id.clone(),
            )))
        }))
        .into()
    });
    let status_actions = if matches!(state, ProviderState::Unavailable(_)) {
        let keep_off = style::control(t.keep_off, ButtonStyle::Quiet).on_press_maybe(
            can_edit.then(|| message(Message::Toggle(catalog.instance_id.clone(), false))),
        );
        Some(
            row![setup_button, keep_off]
                .spacing(4)
                .align_y(Center)
                .into(),
        )
    } else {
        setup_button
    };
    let status = match setup {
        Some(reason) if !reason.trim().is_empty() => reason.trim(),
        Some(_) => t.claude_setup_required,
        None => status,
    };
    let (command_key, command_label) = if catalog.driver == ProviderDriver::Acp {
        ("Command", t.command_title)
    } else {
        ("Binary path", t.binary_path_title)
    };
    let command_placeholder = match catalog.driver {
        ProviderDriver::Codex => "codex",
        ProviderDriver::Claude => "claude",
        ProviderDriver::OpenCode => "opencode",
        ProviderDriver::Pi => "pi",
        ProviderDriver::Acp => "",
        ProviderDriver::Antigravity => "agy",
    };
    let description = if catalog.driver == ProviderDriver::Acp {
        t.command_desc.to_owned()
    } else {
        locale.provider_binary_desc(catalog.driver.label())
    };
    let changes: Option<Element<'a, SettingsMessage>> =
        draft.filter(|draft| **draft != saved).map(|_| {
            container(
                row![
                    ui_text(t.unsaved_changes).size(text_xs()).color(cs.muted),
                    Space::new().width(Fill),
                    style::control(common.cancel, ButtonStyle::Outline)
                        .size(Size::Sm)
                        .on_press_maybe(can_edit.then_some(message(Message::Cancel))),
                    style::control(
                        if editor.busy(Some(&catalog.instance_id)) {
                            common.saving
                        } else {
                            t.save_changes
                        },
                        ButtonStyle::Primary
                    )
                    .size(Size::Sm)
                    .on_press_maybe(can_edit.then_some(message(Message::Save))),
                ]
                .spacing(8)
                .align_y(Center),
            )
            .padding([10, 16])
            .width(Fill)
            .style(|theme| {
                let dark = theme.extended_palette().is_dark;
                let palette = tokens(theme).palette;
                container::Style {
                    background: Some(
                        palette
                            .card
                            .scale_alpha(if dark { 0.92 } else { 1.0 })
                            .into(),
                    ),
                    ..Default::default()
                }
            })
            .into()
        });
    let can_remove = !ice::provider::is_builtin_instance_id(&catalog.instance_id)
        && catalog.driver != ProviderDriver::Antigravity;
    let confirming_remove =
        can_remove && editor.confirm_remove.as_deref() == Some(&catalog.instance_id);
    let remove_confirm_banner = confirming_remove.then(|| {
        let remove_id = catalog.instance_id.clone();
        container(
            container(
                row![
                    ui_text(locale.confirm_remove_provider(&catalog.display_name))
                        .size(text_xs())
                        .color(cs.text),
                    Space::new().width(Fill),
                    style::control(common.cancel, ButtonStyle::Outline)
                        .size(Size::Xs)
                        .on_press(message(Message::ConfirmRemove(None))),
                    style::control(common.remove, ButtonStyle::Destructive)
                        .size(Size::Xs)
                        .on_press_maybe(
                            can_edit.then(|| message(Message::RemoveInstance(remove_id)))
                        ),
                ]
                .spacing(6)
                .align_y(Center),
            )
            .padding([8, 12])
            .width(Fill)
            .style(move |theme| {
                let dark = theme.extended_palette().is_dark;
                let palette = tokens(theme).palette;
                container::Style {
                    background: Some(
                        palette
                            .destructive
                            .scale_alpha(if dark { 0.14 } else { 0.08 })
                            .into(),
                    ),
                    border: iced::border::rounded(rem(0.5)).width(1).color(
                        palette
                            .destructive
                            .scale_alpha(if dark { 0.45 } else { 0.35 }),
                    ),
                    ..Default::default()
                }
            }),
        )
        .padding([6, 16])
    });
    let reset_name = (values.display_name.trim() != catalog.driver.label()
        && !values.display_name.trim().is_empty())
    .then(|| {
        let reset_draft = values.clone();
        let default_name = catalog.driver.label().to_owned();
        style::icon_button(
            lucide::ROTATE_CCW,
            t.reset_display_name_tooltip,
            ButtonStyle::Quiet,
            can_edit.then(move || {
                message(Message::Edit(Draft {
                    display_name: default_name,
                    ..reset_draft
                }))
            }),
        )
    });
    let reset_command =
        (!values.command.is_empty() && catalog.driver != ProviderDriver::Acp).then(|| {
            let reset_draft = values.clone();
            style::icon_button(
                lucide::ROTATE_CCW,
                t.clear_binary_path_tooltip,
                ButtonStyle::Quiet,
                can_edit.then(move || {
                    message(Message::Edit(Draft {
                        command: String::new(),
                        ..reset_draft
                    }))
                }),
            )
        });
    let content = column![
        row![
            brand::provider_icon(Some(catalog.driver), launch::accent(catalog, cs.text), 16),
            ui_text(&catalog.display_name)
                .size(rem(1.0))
                .font(ui_font_semibold()),
            Space::new().width(Fill),
            version(catalog.runtime.version.as_deref(), cs),
            can_remove.then(|| style::icon_button(
                lucide::TRASH_2,
                t.remove_provider_instance_tooltip,
                ButtonStyle::Quiet,
                can_edit.then(|| {
                    let next = if confirming_remove {
                        None
                    } else {
                        Some(catalog.instance_id.clone())
                    };
                    message(Message::ConfirmRemove(next))
                }),
            )),
        ]
        .spacing(8)
        .align_y(Center)
        .padding([rem(0.25), rem(1.0)]),
        remove_confirm_banner,
        Space::new().height(10),
        detail_row_keyed(
            "Status",
            t.status_title,
            Some(status.to_owned()),
            status_actions,
            cs,
        ),
        editor.project.as_ref().map(|project| {
            let overridden = catalog.project_enabled.contains_key(project);
            detail_row(
                t.project_setting_title,
                Some(
                    if overridden {
                        t.project_override
                    } else {
                        t.inherited_from_env
                    }
                    .into(),
                ),
                overridden.then(|| {
                    style::control(t.use_env_setting, ButtonStyle::Quiet)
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
        detail_row_keyed(
            "Display name",
            t.display_name_title,
            None,
            Some(
                row![
                    reset_name,
                    values
                        .instance_settings
                        .as_ref()
                        .map(|_| style::icon_control(
                            lucide::PLUS,
                            ButtonStyle::Quiet,
                            can_edit.then(|| message(Message::AccentPicker))
                        )
                        .size(Size::IconXs)),
                    input(catalog.driver.label(), &values.display_name)
                        .text_size(text_sm())
                        .on_input_maybe(can_edit.then_some(move |value| {
                            message(Message::Edit(Draft {
                                display_name: value,
                                ..name.clone()
                            }))
                        }))
                        .on_submit(message(Message::Save))
                        .width(rem(14.0))
                        .padding([4, 8])
                ]
                .spacing(rem(0.5))
                .align_y(Center)
                .into()
            ),
            cs,
        ),
        values
            .instance_settings
            .as_ref()
            .filter(|_| catalog.driver == ProviderDriver::Claude)
            .map(|settings| claude::usage(values, settings, can_edit, cs)),
        (editor.accent_open && values.instance_settings.is_some())
            .then(|| launch::colors(values, can_edit, cs)),
        (catalog.driver == ProviderDriver::Antigravity).then(|| antigravity::view(
            catalog,
            values,
            &editor.antigravity,
            can_edit,
            draft.is_none(),
            cs
        )),
        (catalog.driver != ProviderDriver::Antigravity)
            .then(|| {
                quota::view(
                    catalog.runtime.usage_limits.as_ref(),
                    catalog.runtime.usage_status.as_deref(),
                    None,
                    cs,
                )
            })
            .flatten(),
        detail_heading(t.runtime_heading),
        detail_row_keyed(
            command_key,
            command_label,
            Some(description),
            Some(
                row![
                    reset_command,
                    input(command_placeholder, &values.command)
                        .text_size(text_sm())
                        .on_input_maybe(can_edit.then_some(move |value| {
                            message(Message::Edit(Draft {
                                command: value,
                                ..command.clone()
                            }))
                        }))
                        .on_submit(message(Message::Save))
                        .width(rem(14.0))
                        .padding([4, 8])
                ]
                .spacing(rem(0.5))
                .align_y(Center)
                .into()
            ),
            cs,
        ),
        values
            .instance_settings
            .as_ref()
            .filter(|_| values.driver != ProviderDriver::Antigravity)
            .map(|settings| launch::runtime(values, settings, can_edit, cs)),
        catalog.runtime.resolved_path.as_ref().map(|path| {
            detail_row(
                t.detected_cli_title,
                Some(path.display().to_string()),
                None,
                cs,
            )
        }),
        values
            .instance_settings
            .as_ref()
            .map(|settings| launch::environment(values, settings, can_edit, cs)),
    ];
    let body = content
        .push(detail_heading(t.models_heading))
        .push(models::view(
            catalog,
            editor,
            can_edit,
            preferences,
            device_favorites,
            cs,
        ))
        .padding([rem(1.0), 0.0])
        .width(Fill)
        .into();
    (body, changes)
}

fn detail_heading(title: &'static str) -> Element<'static, SettingsMessage> {
    container(ui_text(title).size(rem(1.0)).font(ui_font_semibold()))
        .padding(
            Padding::ZERO
                .top(rem(1.5))
                .bottom(rem(0.4375))
                .left(rem(1.0))
                .right(rem(1.0)),
        )
        .into()
}

pub(super) fn detail_row<'a>(
    title: &'static str,
    description: Option<String>,
    control: Option<Element<'a, SettingsMessage>>,
    cs: Colors,
) -> Element<'a, SettingsMessage> {
    detail_row_keyed(title, title, description, control, cs)
}

pub(super) fn detail_row_keyed<'a>(
    key: &'static str,
    title: &'static str,
    description: Option<String>,
    control: Option<Element<'a, SettingsMessage>>,
    cs: Colors,
) -> Element<'a, SettingsMessage> {
    let label = column![
        ui_text(title).size(text_sm()),
        description.map(|description| ui_text(description).size(text_xs()).color(cs.muted)),
    ]
    .spacing(4)
    .width(Fill);
    container(row![label, control].spacing(16).align_y(Center))
        .id(navigation::row_id(key))
        .padding([rem(0.75), rem(1.0)])
        .width(Fill)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_check_turns_switch_off_without_losing_the_error_or_project_override() {
        let mut editor = Editor::default();
        let mut catalog = ProviderCatalog {
            instance_id: "opencode".into(),
            display_name: "OpenCode".into(),
            driver: ProviderDriver::OpenCode,
            enabled: true,
            project_enabled: [("project".into(), false)].into(),
            custom_models: vec![],
            command: None,
            instance_settings: None,
            runtime: Default::default(),
            models: vec![],
            installed: true,
            available: false,
            checked_at: String::new(),
            error: None,
        };
        assert!(editor.provider_state(&catalog).switch_on());

        catalog.error = Some("Incompatible CLI version".into());
        let failed = editor.provider_state(&catalog);
        assert_eq!(
            failed,
            ProviderState::Unavailable("Incompatible CLI version")
        );
        assert!(!failed.switch_on());

        catalog.error = None;
        catalog.available = true;
        assert!(editor.provider_state(&catalog).switch_on());

        editor.project = Some("project".into());
        assert_eq!(editor.provider_state(&catalog), ProviderState::Disabled);
        assert!(!editor.provider_state(&catalog).switch_on());
    }

    #[test]
    fn provider_saves_can_finish_out_of_order() {
        let mut editor = Editor::default();
        let Action::ConfigureProvider(_, Some(pi)) = editor.save(Change::Toggle("pi".into(), true))
        else {
            panic!("Pi toggle did not start")
        };
        assert!(!editor.busy(Some("opencode")));
        let Action::ConfigureProvider(_, Some(opencode)) =
            editor.save(Change::Toggle("opencode".into(), true))
        else {
            panic!("OpenCode toggle did not start")
        };
        assert!(matches!(
            editor.save(Change::Toggle("pi".into(), false)),
            Action::None
        ));
        editor.pending.remove(&opencode);
        assert!(!editor.busy(Some("opencode")) && editor.busy(Some("pi")));
        editor.pending.remove(&pi);
        assert!(editor.pending.is_empty());
    }
}
