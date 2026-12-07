#[cfg(windows)]
pub(in crate::app) mod wsl;
use super::{
    Message as SettingsMessage, group, rem, separator, setting, setting_keyed,
    setting_with_description, text_sm, text_xs, ui_font_medium, ui_text,
};
use crate::app::{
    backend::Backend,
    i18n,
    style::{self, ButtonStyle, Colors},
};
use ice_code_server::sharing::{NetworkEndpoint, SCOPES};
use ice_ui::{input::input, select::select};
use iced::{
    Center, Element, Fill, Length, Task, border,
    widget::{Space, column, container, row, text},
};
use shadcn_iced::{button::Size, checkbox::checkbox, dialog::dialog, font, switch::switch};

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
    ToggleEndpoints,
    SetDefaultEndpoint(std::net::SocketAddr),
    Permissions,
    ToggleClients,
    Form(bool),
    McpDialog(bool),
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
    endpoints_expanded: bool,
    collapsed: bool,
    form: bool,
    mcp_dialog: bool,
    confirm: bool,
    label: String,
    scopes: Vec<String>,
    links: Vec<ice_code_server::sharing::PairingLink>,
    network_error: Option<String>,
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

fn endpoint_row(
    endpoint: NetworkEndpoint,
    is_default: bool,
    cs: Colors,
) -> Element<'static, SettingsMessage> {
    let t = i18n::settings();
    let label = if endpoint.label.is_empty() {
        t.local_network.to_owned()
    } else {
        endpoint.label
    };
    let endpoint_url = format!("http://{}/", endpoint.address);
    let indicator: Element<'static, SettingsMessage> = if is_default {
        container(Space::new().width(3.0).height(rem(1.25)))
            .style(move |_| container::Style {
                background: Some(cs.accent.into()),
                border: border::rounded(2.0),
                ..Default::default()
            })
            .into()
    } else {
        Space::new().width(3.0).height(rem(1.25)).into()
    };
    let action: Element<'static, SettingsMessage> = if is_default {
        container(
            ui_text(t.endpoint_default_badge)
                .size(text_xs())
                .font(ui_font_medium())
                .color(cs.accent),
        )
        .padding([2.0, 8.0])
        .style(move |_| container::Style {
            background: Some(cs.accent.scale_alpha(0.12).into()),
            border: border::rounded(6.0)
                .width(1.0)
                .color(cs.accent.scale_alpha(0.32)),
            ..Default::default()
        })
        .into()
    } else {
        style::control(t.set_as_default, ButtonStyle::Outline)
            .size(Size::Xs)
            .on_press(msg(Message::SetDefaultEndpoint(endpoint.address)))
            .into()
    };
    let info = row![
        ui_text(label)
            .size(text_sm())
            .font(ui_font_medium())
            .wrapping(text::Wrapping::None),
        ui_text(endpoint_url)
            .size(text_xs())
            .color(cs.muted)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(rem(0.75))
    .align_y(Center)
    .width(Fill);
    container(
        row![indicator, info, action]
            .spacing(rem(0.75))
            .align_y(Center),
    )
    .padding([rem(0.625), rem(1.0)])
    .width(Fill)
    .style(move |theme| {
        let dark = theme.extended_palette().is_dark;
        let tint = shadcn_iced::tokens(theme)
            .palette
            .muted
            .scale_alpha(if dark { 0.2 } else { 0.35 });
        container::Style {
            background: Some(tint.into()),
            ..Default::default()
        }
    })
    .into()
}

impl State {
    pub(super) fn dismiss(&mut self) -> bool {
        let open = self.form || self.confirm || self.mcp_dialog;
        self.form = false;
        self.confirm = false;
        self.mcp_dialog = false;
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
            Message::Network(lan) => {
                self.network_error = None;
                if !lan {
                    self.endpoints_expanded = false;
                }
                if let Err(error) = sharing.set_network(lan) {
                    self.network_error = Some(error.to_string());
                }
                Ok(())
            }
            Message::ToggleEndpoints => {
                self.endpoints_expanded = !self.endpoints_expanded;
                Ok(())
            }
            Message::SetDefaultEndpoint(address) => {
                self.network_error = None;
                if let Err(error) = sharing.set_primary_network_address(address) {
                    self.network_error = Some(error.to_string());
                }
                Ok(())
            }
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
            Message::McpDialog(open) => {
                self.mcp_dialog = open;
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
        let locale = i18n::current();
        let t = locale.settings();
        let common = locale.common();
        let Some(sharing) = &backend.sharing else {
            return group(
                t.network_access_title,
                ui_text(
                    backend
                        .sharing_error
                        .as_deref()
                        .unwrap_or(t.connecting_local_service),
                )
                .size(text_sm()),
            );
        };
        let endpoints = sharing.network_endpoints();
        let hidden_endpoint_count = endpoints.len().saturating_sub(1);
        let url = format!("http://{}/mcp", sharing.address());
        let network_description: Element<'a, SettingsMessage> = if sharing.network() {
            if hidden_endpoint_count > 0 {
                let primary_url = format!("http://{}/", sharing.address());
                let toggle_label = if self.endpoints_expanded {
                    common.hide.to_owned()
                } else {
                    format!("+{hidden_endpoint_count}")
                };
                row![
                    ui_text(t.reachable_at_prefix)
                        .size(text_xs())
                        .line_height(1.5)
                        .color(cs.muted),
                    style::control_with(
                        row![
                            ui_text(primary_url)
                                .size(text_xs())
                                .line_height(1.5)
                                .color(cs.muted),
                            ui_text(toggle_label)
                                .size(text_xs())
                                .font(ui_font_medium())
                                .line_height(1.5)
                                .color(cs.text),
                        ]
                        .spacing(6)
                        .align_y(Center),
                        ButtonStyle::Plain,
                    )
                    .height(Length::Shrink)
                    .padding([0.0, 2.0])
                    .on_press(msg(Message::ToggleEndpoints)),
                ]
                .spacing(4)
                .align_y(Center)
                .into()
            } else {
                ui_text(locale.reachable_at(sharing.address()))
                    .size(text_xs())
                    .line_height(1.5)
                    .color(cs.muted)
                    .into()
            }
        } else {
            ui_text(t.network_limited_this_machine)
                .size(text_xs())
                .line_height(1.5)
                .color(cs.muted)
                .into()
        };
        let mut network = column![
            setting(
                t.version_title,
                format!(
                    "{} · http://{}/",
                    env!("CARGO_PKG_VERSION"),
                    sharing.local_address()
                ),
                ui_text(t.desktop_label).size(text_sm()).color(cs.muted)
            ),
            separator(),
            setting_with_description(
                "Network access",
                t.network_access_title,
                network_description,
                switch(sharing.network()).on_toggle(|enabled| msg(Message::Network(enabled))),
            ),
        ];
        if self.endpoints_expanded && sharing.network() && endpoints.len() > 1 {
            for endpoint in endpoints {
                let is_default = endpoint.address == sharing.address();
                network = network
                    .push(separator())
                    .push(endpoint_row(endpoint, is_default, cs));
            }
        }
        if let Some(error) = self.network_error.as_deref().or(sharing.restore_error()) {
            network = network.push(
                container(ui_text(error).size(text_xs()).color(cs.danger))
                    .padding([rem(0.25), rem(1.0)]),
            );
        }
        #[cfg(windows)]
        {
            let mut target_select = select(Some(self.target.clone()), |target| {
                msg(Message::Wsl(target))
            })
            .option(wsl::Target::Off, common.off)
            .option(wsl::Target::Default, t.wsl_default_distro);
            for distro in &self.distributions {
                target_select = target_select.option(distro.clone(), distro.to_string());
            }
            network = network.push(separator()).push(setting_keyed(
                "WSL backend",
                t.wsl_backend_title,
                t.wsl_backend_desc,
                target_select.wide(),
            ));
            if let Some(error) = &self.wsl_error {
                network = network.push(
                    container(ui_text(error).size(text_xs()).color(cs.danger))
                        .padding([rem(0.25), rem(1.0)]),
                );
            }
            if let Some(remote) = &self.remote {
                network = network.push(
                    container(
                        style::control(t.open_wsl_environment, ButtonStyle::Outline).on_press(
                            SettingsMessage::Provider(super::providers::Message::Paired(Ok(
                                remote.clone(),
                            ))),
                        ),
                    )
                    .padding([rem(0.25), rem(1.0)]),
                );
            }
        }
        network = network
            .push(separator())
            .push(setting_keyed(
                "MCP URL",
                t.mcp_url_title,
                url.clone(),
                button(t.copy_url, Message::Copy(url)),
            ))
            .push(separator())
            .push(setting(
                t.preview_tunnel_title,
                t.preview_tunnel_desc,
                ui_text(t.coming_soon).size(text_sm()).color(cs.muted),
            ))
            .push(separator())
            .push(setting(
                t.permissions_title,
                t.session_permissions_desc,
                button(
                    if self.permissions {
                        t.hide_permissions
                    } else {
                        t.show_permissions
                    },
                    Message::Permissions,
                ),
            ));
        if self.permissions {
            for &(id, label) in SCOPES {
                network = network.push(separator()).push(setting(
                    locale.sharing_scope_label(id, label),
                    id,
                    ui_text(t.granted).size(text_xs()).color(cs.muted),
                ));
            }
        }
        let count = 1 + backend.clients.iter().filter(|c| !c.pending).count();
        let mut clients = column![setting_keyed(
            "Authorized clients",
            t.authorized_clients_title,
            locale.clients_connected_count(count),
            row![
                button(
                    if self.collapsed {
                        common.show
                    } else {
                        common.hide
                    },
                    Message::ToggleClients
                ),
                style::control(t.use_in_another_app_mcp, ButtonStyle::Quiet)
                    .size(Size::Sm)
                    .on_press(msg(Message::McpDialog(true))),
                style::control(t.revoke_others, ButtonStyle::Quiet)
                    .size(Size::Sm)
                    .on_press_maybe((count > 1).then(|| msg(Message::Confirm(true)))),
                style::control(t.create_link, ButtonStyle::Primary)
                    .size(Size::Sm)
                    .on_press(msg(Message::Form(true)))
            ]
            .spacing(6)
        )];
        if !self.collapsed {
            clients = clients.push(separator()).push(setting(
                t.ice_code_desktop,
                locale.desktop_client_detail(SCOPES.len()),
                ui_text(t.this_device).size(text_xs()).color(cs.muted),
            ));
            for client in &backend.clients {
                let detail = if client.pending {
                    t.pending_pairing_link.into()
                } else {
                    locale.peer_client_detail(&client.peer, client.scopes.len())
                };
                clients = clients.push(separator()).push(setting(
                    if client.label.is_empty() {
                        t.unnamed_client
                    } else {
                        &client.label
                    },
                    detail,
                    row![
                        self.links
                            .iter()
                            .find(|link| client.pending && link.id == client.id)
                            .map(|link| button(
                                t.copy_link,
                                Message::Copy(link.url(sharing.address()))
                            )),
                        button(t.revoke, Message::Revoke(Some(client.id.clone())))
                    ]
                    .spacing(6),
                ));
            }
        }
        let mut body = column![
            group(sharing.label(), network),
            group(t.clients_group, clients),
        ]
        .spacing(20);
        if let Some(error) = self.error.as_ref().or(backend.sharing_error.as_ref()) {
            body = body.push(ui_text(error).size(text_xs()).color(cs.danger));
        }
        body.into()
    }
    pub(super) fn overlay<'a>(
        &'a self,
        base: Element<'a, SettingsMessage>,
        backend: &'a Backend,
        cs: Colors,
        height: f32,
    ) -> Element<'a, SettingsMessage> {
        let locale = i18n::current();
        let t = locale.settings();
        let common = locale.common();
        if self.mcp_dialog {
            let mcp_url = backend
                .sharing
                .as_ref()
                .map(|s| format!("http://{}/mcp", s.address()))
                .unwrap_or_else(|| "http://127.0.0.1:3774/mcp".to_owned());
            let snippet = serde_json::to_string_pretty(&serde_json::json!({
                "mcpServers": {
                    "ice-code": {
                        "type": "http",
                        "url": mcp_url
                    }
                }
            }))
            .unwrap_or_default();
            let content = column![
                ui_text(t.mcp_url_title).size(text_sm()),
                style::surface(
                    container(text(mcp_url.clone()).size(text_xs()).font(font::mono()))
                        .padding([rem(0.5), rem(0.75)])
                        .width(Fill),
                    cs.surface,
                    6.0,
                ),
                ui_text(t.mcp_config_snippet_title).size(text_sm()),
                style::surface(
                    container(text(snippet.clone()).size(text_xs()).font(font::mono()))
                        .padding([rem(0.5), rem(0.75)])
                        .width(Fill),
                    cs.surface,
                    6.0,
                ),
            ]
            .spacing(8)
            .width(Fill);
            return dialog(base, true)
                .title(t.mcp_dialog_title)
                .description(t.mcp_dialog_desc)
                .width(520.0)
                .on_close(msg(Message::McpDialog(false)))
                .content(content)
                .footer(
                    row![
                        button(common.close, Message::McpDialog(false)),
                        button(t.copy_url, Message::Copy(mcp_url)),
                        style::control(t.copy_config, ButtonStyle::Primary)
                            .size(Size::Sm)
                            .on_press(msg(Message::Copy(snippet))),
                    ]
                    .spacing(8),
                )
                .into();
        }
        if self.confirm {
            return dialog(base, true)
                .title(t.revoke_others_title)
                .description(t.revoke_others_desc)
                .width(440.0)
                .on_close(msg(Message::Confirm(false)))
                .footer(
                    row![
                        button(common.cancel, Message::Confirm(false)),
                        button(t.revoke_others, Message::Revoke(None))
                    ]
                    .spacing(8),
                )
                .into();
        }
        if !self.form {
            return base;
        }
        let mut fields = column![
            ui_text(t.client_label_optional).size(text_sm()),
            input(t.device_name_placeholder, &self.label).on_input(|v| msg(Message::Label(v))),
            ui_text(t.permissions_title).size(text_sm()),
        ]
        .spacing(8);
        for &(id, label) in SCOPES {
            fields = fields.push(
                checkbox(self.scopes.iter().any(|scope| scope == id))
                    .label(locale.sharing_scope_label(id, label))
                    .on_toggle(move |on| msg(Message::Scope(id, on))),
            );
        }
        if self.scopes.is_empty() {
            fields = fields.push(ui_text(t.select_at_least_one_permission).size(text_xs()));
        }
        if let Some(error) = &self.error {
            fields = fields.push(ui_text(error).size(text_xs()));
        }
        dialog(base, true)
            .title(t.create_pairing_link_title)
            .description(t.create_pairing_link_desc)
            .width(480.0)
            .on_close(msg(Message::Form(false)))
            .content(crate::app::scrolling::vertical(fields, |scroll| {
                scroll.height((height - 210.0).clamp(90.0, 400.0))
            }))
            .footer(
                row![
                    button(common.cancel, Message::Form(false)),
                    style::control(t.create_link, ButtonStyle::Primary).on_press_maybe(
                        (!self.scopes.is_empty() && self.label.chars().count() <= 160)
                            .then(|| msg(Message::Create))
                    )
                ]
                .spacing(8),
            )
            .into()
    }
}
