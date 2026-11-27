use iced::{
    Center, Element, Fill,
    widget::{column, row, text},
};
use shadcn_iced::{button::Size, input::input, separator::separator, switch::switch};
use t3coder_server::local::{ProviderCatalog, ProviderDriver};

use super::{Action, Message as SettingsMessage, Settings, group, setting};
use crate::app::{
    backend::Backend,
    brand,
    style::{self, ButtonStyle, Colors},
};

#[derive(Clone, Debug)]
pub(in crate::app) struct Draft {
    pub(in crate::app) id: String,
    pub(in crate::app) driver: ProviderDriver,
    pub(in crate::app) display_name: String,
    pub(in crate::app) command: String,
    pub(in crate::app) enabled: bool,
    pub(in crate::app) create: bool,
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
    Edit(Draft),
    AddAcp,
    Id(String),
    DisplayName(String),
    Command(String),
    Enabled(bool),
    Save,
    Saved(Result<(), String>),
    Cancel,
}

#[derive(Default)]
pub(super) struct Editor {
    draft: Option<Draft>,
    saving: bool,
}

impl Settings {
    pub(super) fn update_provider(&mut self, message: Message) -> Action {
        match message {
            Message::Saved(Ok(())) => {
                self.provider_editor = Editor::default();
            }
            Message::Saved(Err(error)) => {
                self.provider_editor.saving = false;
                self.set_error(error);
            }
            _ if self.provider_editor.saving => {}
            Message::Edit(draft) => self.provider_editor.draft = Some(draft),
            Message::AddAcp => self.provider_editor.draft = Some(Draft::acp()),
            Message::Cancel => self.provider_editor.draft = None,
            message => {
                let Some(draft) = &mut self.provider_editor.draft else {
                    return Action::None;
                };
                match message {
                    Message::Id(id) => draft.id = id,
                    Message::DisplayName(name) => draft.display_name = name,
                    Message::Command(command) => draft.command = command,
                    Message::Enabled(enabled) => draft.enabled = enabled,
                    Message::Save => {
                        self.provider_editor.saving = true;
                        return Action::ConfigureProvider(draft.clone());
                    }
                    _ => {}
                }
            }
        }
        Action::None
    }
}

pub(super) fn list<'a>(
    editor: &'a Editor,
    backend: &'a Backend,
    cs: Colors,
) -> Element<'a, SettingsMessage> {
    let mut rows = column![];
    if let Some(catalogs) = &backend.providers {
        for catalog in catalogs.values() {
            let status = if !catalog.enabled {
                "Disabled".into()
            } else if catalog.available {
                format!("Ready · {} models", catalog.models.len())
            } else {
                catalog.error.clone().unwrap_or_else(|| "Checking…".into())
            };
            let actions = row![
                text(&catalog.instance_id).size(12).color(cs.muted),
                style::control("Configure", ButtonStyle::Quiet)
                    .size(Size::Sm)
                    .on_press(SettingsMessage::Provider(Message::Edit(Draft::edit(
                        catalog
                    )))),
            ]
            .spacing(8)
            .align_y(Center);
            rows = rows.push(setting(&catalog.display_name, status, actions));
        }
    }
    rows = rows.push(setting(
        "Status",
        if backend.providers.is_none() {
            "Waiting for the local service"
        } else {
            "Refresh model directories and provider availability."
        },
        row![
            style::control("Refresh", ButtonStyle::Quiet).on_press_maybe(
                backend
                    .session
                    .is_some()
                    .then_some(SettingsMessage::RefreshProviders)
            ),
            style::control("Add ACP agent", ButtonStyle::Plain).on_press_maybe(
                backend
                    .session
                    .is_some()
                    .then_some(SettingsMessage::Provider(Message::AddAcp))
            ),
        ]
        .spacing(7),
    ));
    if let Some(draft) = &editor.draft {
        rows = rows.push(separator()).push(form(draft, editor.saving, cs));
    }
    group("Providers", rows)
}

fn form(draft: &Draft, saving: bool, cs: Colors) -> Element<'_, SettingsMessage> {
    let command_label = if draft.driver == ProviderDriver::Acp {
        "Command"
    } else {
        "Binary path"
    };
    let id = input("Provider ID", &draft.id)
        .on_input(|id| SettingsMessage::Provider(Message::Id(id)))
        .width(220);
    let name = input("Display name", &draft.display_name)
        .on_input(|name| SettingsMessage::Provider(Message::DisplayName(name)))
        .width(220);
    let program = input(command_label, &draft.command)
        .on_input(|command| SettingsMessage::Provider(Message::Command(command)))
        .width(220);
    let button = style::control(
        if saving { "Saving…" } else { "Save" },
        ButtonStyle::Primary,
    )
    .on_press_maybe((!saving).then_some(SettingsMessage::Provider(Message::Save)));
    column![
        row![
            brand::provider_icon(Some(draft.driver), cs.muted, 17),
            text(draft.driver.label())
                .size(14)
                .font(shadcn_iced::font::semibold()),
        ]
        .align_y(Center)
        .spacing(7)
        .padding([10, 12]),
        draft.create.then(|| setting(
            "Provider ID",
            "Identifier used in configuration and model selections.",
            id
        )),
        setting("Display name", "Name shown in the model picker.", name),
        setting(
            command_label,
            "Program used to start the provider.",
            program
        ),
        setting(
            "Enabled",
            "Make this instance available to new threads.",
            switch(draft.enabled)
                .disabled(saving)
                .on_toggle(|enabled| SettingsMessage::Provider(Message::Enabled(enabled))),
        ),
        row![
            style::control("Cancel", ButtonStyle::Quiet)
                .on_press_maybe((!saving).then_some(SettingsMessage::Provider(Message::Cancel))),
            button,
        ]
        .spacing(7)
        .padding([9, 12]),
    ]
    .width(Fill)
    .into()
}
