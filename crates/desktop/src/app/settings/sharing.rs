#[cfg(windows)]
pub(in crate::app) mod wsl;
use super::{Message as SettingsMessage, TEXT_SM, TEXT_XS, group, separator, setting};
use crate::app::{
    backend::Backend,
    style::{self, ButtonStyle, Colors},
};
use ice_code_server::sharing::SCOPES;
use ice_ui::{input::input, select::select};
use iced::{
    Element, Task,
    widget::{column, row, text},
};
use shadcn_iced::{button::Size, checkbox::checkbox, dialog::dialog};

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    #[cfg(windows)]
    Wsl(wsl::Target),
    #[cfg(windows)]
    WslList(Result<Vec<wsl::Target>, String>),
    #[cfg(windows)]
    WslStatus(
        wsl::Target,
        Result<super::providers::remote::Remote, String>,
    ),
    Network(bool),
    Permissions,
    ToggleClients,
    Form(bool),
    Label(String),
    Scope(&'static str, bool),
    Create,
    Copy(String),
    Confirm(bool),
    Revoke(Option<String>),
}

#[derive(Default)]
pub(in crate::app) struct State {
    #[cfg(windows)]
    pub(super) target: wsl::Target,
    #[cfg(windows)]
    distributions: Vec<wsl::Target>,
    #[cfg(windows)]
    desired: Option<tokio::sync::watch::Sender<wsl::Target>>,
    #[cfg(windows)]
    remote: Option<super::providers::remote::Remote>,
    #[cfg(windows)]
    wsl_error: Option<String>,
    permissions: bool,
    collapsed: bool,
    form: bool,
    confirm: bool,
    label: String,
    scopes: Vec<String>,
    links: Vec<ice_code_server::sharing::PairingLink>,
    error: Option<String>,
}

fn msg(message: Message) -> SettingsMessage {
    SettingsMessage::Sharing(message)
}

fn button(label: &str, message: Message) -> Element<'_, SettingsMessage> {
    style::control(label, ButtonStyle::Quiet)
        .size(Size::Sm)
        .on_press(msg(message))
        .into()
}

impl State {
    pub(super) fn dismiss(&mut self) -> bool {
        let open = self.form || self.confirm;
        self.form = false;
        self.confirm = false;
        open
    }
    #[cfg(windows)]
    pub(in crate::app) fn start_wsl(&mut self, target: wsl::Target) -> Task<SettingsMessage> {
        self.target = target.clone();
        let (sender, task) = wsl::start(target);
        self.desired = Some(sender);
        Task::batch([
            task,
            Task::perform(wsl::distributions(), |v| {
                msg(Message::WslList(v.map_err(|e| e.to_string())))
            }),
        ])
    }
    pub(in crate::app) fn update(
        &mut self,
        message: Message,
        backend: &mut Backend,
    ) -> Task<SettingsMessage> {
        self.error = None;
        let Some(sharing) = &mut backend.sharing else {
            return Task::none();
        };
        self.links.retain(|link| {
            backend
                .clients
                .iter()
                .any(|client| client.id == link.id && client.pending)
        });
        let result = match message {
            #[cfg(windows)]
            Message::WslList(list) => {
                match list {
                    Ok(list) => self.distributions = list,
                    Err(e) => self.wsl_error = Some(e),
                };
                Ok(())
            }
            #[cfg(windows)]
            Message::Wsl(target) => {
                self.remote = None;
                self.wsl_error = None;
                self.target = target.clone();
                if let Some(tx) = &self.desired {
                    tx.send_replace(target);
                }
                Ok(())
            }
            #[cfg(windows)]
            Message::WslStatus(target, result) => {
                if target == self.target {
                    match result {
                        Ok(remote) => self.remote = Some(remote),
                        Err(e) => {
                            self.remote = None;
                            self.wsl_error = Some(e)
                        }
                    }
                }
                Ok(())
            }
            Message::Network(lan) => sharing.set_network(lan),
            Message::ToggleClients => {
                self.collapsed = !self.collapsed;
                Ok(())
            }
            Message::Permissions => {
                self.permissions = !self.permissions;
                Ok(())
            }
            Message::Form(open) => {
                self.form = open;
                self.collapsed = false;
                self.label.clear();
                self.scopes = ice_code_server::sharing::standard_scopes();
                Ok(())
            }
            Message::Label(label) => {
                self.label = label;
                Ok(())
            }
            Message::Scope(id, on) => {
                self.scopes.retain(|s| s != id);
                if on {
                    self.scopes.push(id.into());
                }
                Ok(())
            }
            Message::Create => sharing.create(&self.label, &self.scopes).map(|link| {
                self.form = false;
                self.links.push(link);
            }),
            Message::Copy(value) => return iced::clipboard::write(value),
            Message::Confirm(on) => {
                self.confirm = on;
                self.collapsed = false;
                Ok(())
            }
            Message::Revoke(id) => {
                self.confirm = false;
                sharing.revoke(id.as_deref())
            }
        };
        self.error = result.err().map(|e| e.to_string());
        Task::none()
    }

    pub(super) fn view<'a>(
        &'a self,
        backend: &'a Backend,
        cs: Colors,
    ) -> Element<'a, SettingsMessage> {
        let Some(sharing) = &backend.sharing else {
            return group(
                "Network access",
                text(
                    backend
                        .sharing_error
                        .as_deref()
                        .unwrap_or("Connecting to the local service…"),
                ),
            );
        };
        let mode = if sharing.network() {
            "Local network"
        } else {
            "This machine"
        };
        let url = format!("http://{}/mcp", sharing.address());
        let mut network = column![
            setting(
                "Version",
                format!(
                    "{} · http://{}/",
                    env!("CARGO_PKG_VERSION"),
                    sharing.local_address()
                ),
                text("Desktop").size(TEXT_SM).color(cs.muted)
            ),
            separator(),
            setting(
                "Network access",
                format!("Reachable at http://{}/", sharing.address()),
                select(Some(mode), |v| msg(Message::Network(v == "Local network")))
                    .options(["This machine", "Local network"])
            ),
        ];
        if let Some(error) = sharing.restore_error() {
            network = network.push(text(error).size(TEXT_XS).color(cs.danger));
        }
        #[cfg(windows)]
        {
            let mut targets = vec![wsl::Target::Off, wsl::Target::Default];
            targets.extend_from_slice(&self.distributions);
            network = network.push(separator()).push(setting(
                "WSL backend",
                "Run the selected distribution alongside Windows. Projects stay on their current filesystem.",
                select(Some(self.target.clone()), |target| msg(Message::Wsl(target))).options(targets).wide(),
            ));
            if let Some(error) = &self.wsl_error {
                network = network.push(text(error).size(TEXT_XS).color(cs.danger));
            }
            if let Some(remote) = &self.remote {
                network = network.push(
                    style::control("Open WSL environment", ButtonStyle::Outline).on_press(
                        SettingsMessage::Provider(super::providers::Message::Paired(Ok(
                            remote.clone()
                        ))),
                    ),
                );
            }
        }
        network = network
            .push(separator())
            .push(setting(
                "MCP URL",
                url.clone(),
                button("Copy URL", Message::Copy(url)),
            ))
            .push(separator())
            .push(setting(
                "Preview tunnel",
                "Share a preview outside your network.",
                text("Coming soon").size(TEXT_SM).color(cs.muted),
            ))
            .push(separator())
            .push(setting(
                "Permissions",
                "Permissions available to this desktop session.",
                button(
                    if self.permissions {
                        "Hide permissions"
                    } else {
                        "Show permissions"
                    },
                    Message::Permissions,
                ),
            ));
        if self.permissions {
            for (id, label) in SCOPES {
                network = network.push(separator()).push(setting(
                    label,
                    *id,
                    text("Granted").size(TEXT_XS).color(cs.muted),
                ));
            }
        }
        let count = 1 + backend.clients.iter().filter(|c| !c.pending).count();
        let mut clients = column![setting(
            "Authorized clients",
            format!("{count} connected or paired"),
            row![
                button(
                    if self.collapsed { "Show" } else { "Hide" },
                    Message::ToggleClients
                ),
                style::control("Use in another app (MCP)", ButtonStyle::Quiet).size(Size::Sm),
                style::control("Revoke others", ButtonStyle::Quiet)
                    .size(Size::Sm)
                    .on_press_maybe((count > 1).then(|| msg(Message::Confirm(true)))),
                style::control("Create link", ButtonStyle::Primary)
                    .size(Size::Sm)
                    .on_press(msg(Message::Form(true)))
            ]
            .spacing(6)
        )];
        if !self.collapsed {
            clients = clients.push(separator()).push(setting(
                "Ice Code Desktop",
                format!("Desktop · 127.0.0.1 · {} permissions", SCOPES.len()),
                text("This device").size(TEXT_XS).color(cs.muted),
            ));
            for client in &backend.clients {
                let detail = if client.pending {
                    "Pending pairing link".into()
                } else {
                    format!("{} · {} permissions", client.peer, client.scopes.len())
                };
                clients = clients.push(separator()).push(setting(
                    if client.label.is_empty() {
                        "Unnamed client"
                    } else {
                        &client.label
                    },
                    detail,
                    row![
                        self.links
                            .iter()
                            .find(|link| client.pending && link.id == client.id)
                            .map(|link| button(
                                "Copy link",
                                Message::Copy(link.url(sharing.address()))
                            )),
                        button("Revoke", Message::Revoke(Some(client.id.clone())))
                    ]
                    .spacing(6),
                ));
            }
        }
        let mut body =
            column![group(sharing.label(), network), group("Clients", clients),].spacing(20);
        if let Some(error) = self.error.as_ref().or(backend.sharing_error.as_ref()) {
            body = body.push(text(error).size(TEXT_XS).color(cs.danger));
        }
        body.into()
    }
    pub(super) fn overlay<'a>(
        &'a self,
        base: Element<'a, SettingsMessage>,
        height: f32,
    ) -> Element<'a, SettingsMessage> {
        if self.confirm {
            return dialog(base, true)
                .title("Revoke other clients?")
                .description("Paired clients will lose access immediately.")
                .width(440.0)
                .on_close(msg(Message::Confirm(false)))
                .footer(
                    row![
                        button("Cancel", Message::Confirm(false)),
                        button("Revoke others", Message::Revoke(None))
                    ]
                    .spacing(8),
                )
                .into();
        }
        if !self.form {
            return base;
        }
        let mut fields = column![
            text("Client label (optional)").size(TEXT_SM),
            input("Device name", &self.label).on_input(|v| msg(Message::Label(v))),
            text("Permissions").size(TEXT_SM),
        ]
        .spacing(8);
        for &(id, label) in SCOPES {
            fields = fields.push(
                checkbox(self.scopes.iter().any(|scope| scope == id))
                    .label(label)
                    .on_toggle(move |on| msg(Message::Scope(id, on))),
            );
        }
        if self.scopes.is_empty() {
            fields = fields.push(text("Select at least one permission.").size(TEXT_XS));
        }
        if let Some(error) = &self.error {
            fields = fields.push(text(error).size(TEXT_XS));
        }
        dialog(base, true)
            .title("Create pairing link")
            .description("Choose the permissions to grant when this link is used.")
            .width(480.0)
            .on_close(msg(Message::Form(false)))
            .content(crate::app::scrolling::vertical(fields, |scroll| {
                scroll.height((height - 210.0).clamp(90.0, 400.0))
            }))
            .footer(
                row![
                    button("Cancel", Message::Form(false)),
                    style::control("Create link", ButtonStyle::Primary).on_press_maybe(
                        (!self.scopes.is_empty() && self.label.chars().count() <= 160)
                            .then(|| msg(Message::Create))
                    )
                ]
                .spacing(8),
            )
            .into()
    }
}
