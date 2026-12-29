use ice::sharing::{Client, PairingLink, PublicOrigin, SessionLifetime};
use std::net::SocketAddr;

mod pairing;
pub use pairing::Target as PairingTarget;

pub struct Info<'a> {
    pub label: &'a str,
    pub environments: Vec<ice::environment::EnvironmentIdentity>,
    pub local_address: SocketAddr,
    pub address: SocketAddr,
    pub public_origin: Option<PublicOrigin>,
    pub network: bool,
    pub endpoints: Vec<NetworkEndpoint>,
    pub restore_error: Option<&'a str>,
}

pub enum Operation<'a> {
    Network(bool),
    Primary(SocketAddr),
    PublicOrigin(Option<PublicOrigin>),
    Create {
        label: &'a str,
        scopes: &'a [String],
        local: bool,
        environments: &'a [uuid::Uuid],
        lifetime: SessionLifetime,
    },
    Revoke(Option<&'a str>),
}
#[cfg(windows)]
pub mod wsl;
use super::{
    Message as SettingsMessage, card, group, group_with_icon, navigation, rem, separator, setting,
    setting_keyed, setting_with_description, text_sm, text_xs, ui_font_medium, ui_text,
};
use crate::{
    Context, i18n,
    motion::{self, Spring, SpringParams},
    style::{self, ButtonStyle, Colors},
};
use ice::sharing::{NetworkEndpoint, SCOPES};
use ice_ui::Element;
use ice_ui::input::input;
#[cfg(windows)]
use ice_ui::select::select;
use iced::{
    Center, Fill, Length, Task, border,
    widget::{Space, column, container, rich_text, row, span, text},
};
use shadcn_iced::{
    button::Size, checkbox::checkbox, dialog::dialog, font, icon::lucide, switch::switch,
};

#[derive(Clone, Debug)]
pub enum Message {
    #[cfg(windows)]
    Wsl(wsl::Target),
    #[cfg(windows)]
    WslList(Result<Vec<wsl::Target>, String>),
    #[cfg(windows)]
    WslStatus(
        wsl::Target,
        Result<super::providers::remote::Remote, String>,
    ),
    IncludeLocal(bool),
    IncludeEnvironment(uuid::Uuid, bool),
    RequestNetwork(bool),
    CancelNetwork,
    ConfirmNetwork,
    PublicOriginForm(bool),
    PublicAddress(String),
    RepeatAddress(String),
    AcceptPublicRisk(bool),
    TrustPublicOrigin,
    RemovePublicOrigin,
    ToggleEndpoints,
    SetDefaultEndpoint(std::net::SocketAddr),
    Permissions,
    ToggleClients,
    Form(bool),
    McpDialog(bool),
    Label(String),
    Lifetime(SessionLifetime),
    Scope(&'static str, bool),
    Create,
    Share(String, Option<PairingTarget>),
    HideShare,
    CopyPairing(String, PairingTarget),
    Copy(String),
    Confirm(bool),
    Revoke(Option<String>),
}

#[derive(Default)]
struct PublicOriginForm {
    address: String,
    repeated: String,
    accepted: bool,
}

impl PublicOriginForm {
    fn confirmed(&self) -> Option<PublicOrigin> {
        PublicOrigin::parse(&self.address)
            .filter(|origin| self.accepted && self.repeated == origin.as_str())
    }
}

pub struct State {
    #[cfg(windows)]
    pub(super) target: wsl::Target,
    #[cfg(windows)]
    distributions: Vec<wsl::Target>,
    #[cfg(windows)]
    desired: Option<tokio::sync::watch::Sender<wsl::Target>>,
    #[cfg(windows)]
    pub(super) remote: Option<super::providers::remote::Remote>,
    #[cfg(windows)]
    wsl_error: Option<String>,
    include_local: bool,
    environments: Vec<uuid::Uuid>,
    permissions: bool,
    endpoints_expanded: bool,
    pending_network: Option<bool>,
    public_origin_form: Option<PublicOriginForm>,
    permissions_spring: Spring,
    collapsed: bool,
    clients_spring: Spring,
    form: bool,
    mcp_dialog: bool,
    confirm: bool,
    label: String,
    lifetime: SessionLifetime,
    scopes: Vec<String>,
    links: Vec<ice::sharing::PairingLink>,
    share: Option<pairing::Panel>,
    network_error: Option<String>,
    error: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            #[cfg(windows)]
            target: wsl::Target::default(),
            #[cfg(windows)]
            distributions: Vec::new(),
            #[cfg(windows)]
            desired: None,
            #[cfg(windows)]
            remote: None,
            #[cfg(windows)]
            wsl_error: None,
            include_local: true,
            environments: Vec::new(),
            permissions: false,
            endpoints_expanded: false,
            pending_network: None,
            public_origin_form: None,
            permissions_spring: Spring::settled(0.0, SpringParams::SNAPPY),
            collapsed: true,
            clients_spring: Spring::settled(0.0, SpringParams::SNAPPY),
            form: false,
            mcp_dialog: false,
            confirm: false,
            label: String::new(),
            lifetime: SessionLifetime::default(),
            scopes: Vec::new(),
            links: Vec::new(),
            share: None,
            network_error: None,
            error: None,
        }
    }
}

fn msg(message: Message) -> SettingsMessage {
    SettingsMessage::Sharing(message)
}

fn outline_button(label: &str, message: Message) -> Element<'_, SettingsMessage> {
    style::control(label, ButtonStyle::Outline)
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
    let label = if endpoint.address.ip().is_loopback() {
        t.this_machine.to_owned()
    } else if endpoint.label.is_empty() {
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
    pub fn sync_clients(&mut self, clients: &[Client]) {
        self.links.retain(|link| {
            clients
                .iter()
                .any(|client| client.id == link.id && client.pending)
        });
        if let Some(panel) = &self.share
            && !self.links.iter().any(|link| link.id == panel.id)
        {
            self.share = None;
        }
    }

    pub(super) fn hide_share(&mut self) {
        self.share = None;
    }

    fn reset_share_target(&mut self) {
        if let Some(panel) = &mut self.share {
            panel.reset_target();
        }
    }

    pub(super) fn is_animating(&self) -> bool {
        self.permissions_spring.is_active() || self.clients_spring.is_active()
    }

    pub(super) fn advance_motion(&mut self, dt: f32) {
        self.permissions_spring.step(dt);
        self.clients_spring.step(dt);
    }

    pub(super) fn dismiss(&mut self) -> bool {
        let open = self.form
            || self.confirm
            || self.mcp_dialog
            || self.pending_network.is_some()
            || self.public_origin_form.is_some();
        if !open {
            return self.share.take().is_some();
        }
        self.public_origin_form = None;
        self.form = false;
        self.confirm = false;
        self.mcp_dialog = false;
        self.pending_network = None;
        true
    }
    #[cfg(windows)]
    pub fn start_wsl(&mut self, target: wsl::Target) -> Task<SettingsMessage> {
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
    pub fn update(
        &mut self,
        message: Message,
        clients: &mut Vec<Client>,
        apply: impl FnOnce(Operation<'_>, &mut Vec<Client>) -> std::io::Result<Option<PairingLink>>,
    ) -> Task<SettingsMessage> {
        self.error = None;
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
                        Ok(remote) => {
                            self.remote = Some(remote.clone());
                            return Task::done(SettingsMessage::Provider(
                                super::providers::Message::Managed(remote),
                            ));
                        }
                        Err(e) => {
                            self.remote = None;
                            self.wsl_error = Some(e)
                        }
                    }
                }
                Ok(())
            }
            Message::RequestNetwork(lan) => {
                self.network_error = None;
                self.pending_network = Some(lan);
                Ok(())
            }
            Message::CancelNetwork => {
                self.pending_network = None;
                Ok(())
            }
            Message::ConfirmNetwork => {
                self.network_error = None;
                if let Some(lan) = self.pending_network.take() {
                    if !lan {
                        self.endpoints_expanded = false;
                    }
                    if let Err(error) = apply(Operation::Network(lan), clients) {
                        self.network_error = Some(error.to_string());
                    } else {
                        self.reset_share_target();
                    }
                }
                Ok(())
            }
            Message::PublicOriginForm(open) => {
                self.public_origin_form = open.then(PublicOriginForm::default);
                Ok(())
            }
            Message::PublicAddress(address) => {
                if let Some(form) = &mut self.public_origin_form {
                    form.address = address;
                    form.repeated.clear();
                    form.accepted = false;
                }
                Ok(())
            }
            Message::RepeatAddress(value) => {
                if let Some(form) = &mut self.public_origin_form {
                    form.repeated = value;
                }
                Ok(())
            }
            Message::AcceptPublicRisk(accepted) => {
                if let Some(form) = &mut self.public_origin_form {
                    form.accepted = accepted;
                }
                Ok(())
            }
            Message::TrustPublicOrigin => {
                let Some(origin) = self
                    .public_origin_form
                    .as_ref()
                    .and_then(PublicOriginForm::confirmed)
                else {
                    return Task::none();
                };
                apply(Operation::PublicOrigin(Some(origin)), clients).map(|_| {
                    self.public_origin_form = None;
                    self.reset_share_target();
                })
            }
            Message::RemovePublicOrigin => {
                apply(Operation::PublicOrigin(None), clients).map(|_| self.reset_share_target())
            }
            Message::ToggleEndpoints => {
                self.endpoints_expanded = !self.endpoints_expanded;
                Ok(())
            }
            Message::SetDefaultEndpoint(address) => {
                self.network_error = None;
                if let Err(error) = apply(Operation::Primary(address), clients) {
                    self.network_error = Some(error.to_string());
                } else {
                    self.reset_share_target();
                }
                Ok(())
            }
            Message::ToggleClients => {
                self.collapsed = !self.collapsed;
                if self.collapsed {
                    self.hide_share();
                }
                self.clients_spring
                    .animate_to(if self.collapsed { 0.0 } else { 1.0 });
                Ok(())
            }
            Message::Permissions => {
                self.permissions = !self.permissions;
                self.permissions_spring
                    .animate_to(if self.permissions { 1.0 } else { 0.0 });
                Ok(())
            }
            Message::Form(open) => {
                self.form = open;
                if open {
                    self.collapsed = false;
                    self.clients_spring.animate_to(1.0);
                }
                self.label.clear();
                self.lifetime = SessionLifetime::default();
                self.scopes = ice::sharing::standard_scopes();
                self.include_local = true;
                self.environments.clear();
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
            Message::Lifetime(lifetime) => {
                self.lifetime = lifetime;
                Ok(())
            }
            Message::IncludeLocal(on) => {
                self.include_local = on;
                Ok(())
            }
            Message::IncludeEnvironment(id, on) => {
                self.environments.retain(|selected| *selected != id);
                if on {
                    self.environments.push(id);
                }
                Ok(())
            }
            Message::Scope(id, on) => {
                self.scopes.retain(|s| s != id);
                if on {
                    self.scopes.push(id.into());
                }
                Ok(())
            }
            Message::Create => apply(
                Operation::Create {
                    label: &self.label,
                    scopes: &self.scopes,
                    local: self.include_local,
                    environments: &self.environments,
                    lifetime: self.lifetime,
                },
                clients,
            )
            .map(|link| {
                self.form = false;
                self.collapsed = false;
                if let Some(link) = link {
                    self.share = Some(pairing::Panel::new(&link, None));
                    self.links.push(link);
                }
            }),
            Message::Share(id, target) => {
                self.share = self
                    .links
                    .iter()
                    .find(|link| link.id == id)
                    .map(|link| pairing::Panel::new(link, target));
                Ok(())
            }
            Message::HideShare => {
                self.hide_share();
                Ok(())
            }
            Message::CopyPairing(id, target) => {
                self.sync_clients(clients);
                if let Some(link) = self.links.iter().find(|link| link.id == id) {
                    return iced::clipboard::write(target.url(link));
                }
                Ok(())
            }
            Message::Copy(value) => return iced::clipboard::write(value),
            Message::Confirm(on) => {
                self.confirm = on;
                if on {
                    self.collapsed = false;
                    self.clients_spring.animate_to(1.0);
                }
                Ok(())
            }
            Message::Revoke(id) => {
                self.confirm = false;
                apply(Operation::Revoke(id.as_deref()), clients).map(|_| ())
            }
        };
        self.sync_clients(clients);
        self.error = result.err().map(|e| e.to_string());
        Task::none()
    }

    pub(super) fn view<'a>(
        &'a self,
        backend: &Context<'a>,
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
                        .map(String::as_str)
                        .unwrap_or(t.connecting_local_service),
                )
                .size(text_sm()),
            );
        };
        let endpoints = &sharing.endpoints;
        let hidden_endpoint_count = endpoints.len().saturating_sub(1);
        let local_mcp_url = format!("http://{}/mcp", sharing.local_address);
        let network_description: Element<'a, SettingsMessage> = if sharing.network {
            if hidden_endpoint_count > 0 {
                let primary_url = format!("http://{}/", sharing.address);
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
                        rich_text::<(), _, _, _>(vec![
                            span(primary_url).color(cs.muted).underline(true),
                            span("  ").underline(true),
                            span(toggle_label)
                                .color(cs.text)
                                .font(ui_font_medium())
                                .underline(true),
                        ])
                        .size(text_xs())
                        .line_height(1.5),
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
                ui_text(locale.reachable_at(sharing.address))
                    .size(text_xs())
                    .line_height(1.5)
                    .color(cs.muted)
                    .into()
            }
        } else {
            ui_text(if sharing.public_origin.is_some() {
                t.public_origin_lan_off
            } else {
                t.network_limited_this_machine
            })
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
                    sharing.local_address
                ),
                ui_text(t.desktop_label).size(text_sm()).color(cs.muted)
            ),
            separator(),
            setting_with_description(
                "Network access",
                t.network_access_title,
                network_description,
                switch(sharing.network).on_toggle(|enabled| msg(Message::RequestNetwork(enabled))),
            ),
        ];
        if self.endpoints_expanded && sharing.network && endpoints.len() > 1 {
            for endpoint in endpoints.iter().cloned() {
                let is_default = endpoint.address == sharing.address;
                network = network
                    .push(separator())
                    .push(endpoint_row(endpoint, is_default, cs));
            }
        }
        if let Some(error) = self.network_error.as_deref().or(sharing.restore_error) {
            network = network.push(
                container(ui_text(error).size(text_xs()).color(cs.danger))
                    .padding([rem(0.25), rem(1.0)]),
            );
        }
        let (description, action) = match &sharing.public_origin {
            Some(origin) => (
                origin.as_str(),
                outline_button(common.remove, Message::RemovePublicOrigin),
            ),
            None => (
                t.public_origin_desc,
                outline_button(common.add, Message::PublicOriginForm(true)),
            ),
        };
        network = network.push(separator()).push(setting_keyed(
            "Trusted public address",
            t.public_origin_title,
            description,
            action,
        ));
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
            let mut controls = row![target_select.wide()].align_y(Center).spacing(6);
            if let Some(remote) = &self.remote {
                let open = style::control(common.open, ButtonStyle::Outline)
                    .size(Size::Xs)
                    .on_press(SettingsMessage::Provider(
                        super::providers::Message::Paired(Ok(remote.clone())),
                    ));
                controls = controls.push(ice_ui::tooltip(open, t.open_wsl_environment));
            }
            network = network.push(separator()).push(setting_keyed(
                "WSL backend",
                t.wsl_backend_title,
                t.wsl_backend_desc,
                controls,
            ));
            if let Some(error) = &self.wsl_error {
                network = network.push(
                    container(ui_text(error).size(text_xs()).color(cs.danger))
                        .padding([rem(0.25), rem(1.0)]),
                );
            }
        }
        let permissions_chevron = if self.permissions {
            lucide::CHEVRON_DOWN
        } else {
            lucide::CHEVRON_RIGHT
        };
        let permissions_row = container(
            style::control_with(
                row![
                    ui_text(t.permissions_title)
                        .size(text_sm())
                        .font(ui_font_medium()),
                    permissions_chevron.sized(13).color(cs.muted),
                ]
                .spacing(6)
                .align_y(Center),
                ButtonStyle::Plain,
            )
            .size(Size::Sm)
            .padding([rem(0.25), rem(0.25)])
            .on_press(msg(Message::Permissions)),
        )
        .padding([rem(0.5), rem(0.75)])
        .width(Fill);
        network = network
            .push(separator())
            .push(setting_keyed(
                "MCP URL",
                t.mcp_url_title,
                locale.mcp_url_desc(&local_mcp_url),
                outline_button(t.copy_short, Message::Copy(local_mcp_url)),
            ))
            .push(separator())
            .push(setting(
                t.preview_tunnel_title,
                t.preview_tunnel_desc,
                ui_text(t.coming_soon).size(text_sm()).color(cs.muted),
            ))
            .push(separator())
            .push(permissions_row);
        let permissions_progress = self
            .permissions_spring
            .effective(if self.permissions { 1.0 } else { 0.0 })
            .clamp(0.0, 1.0);
        if self.permissions || permissions_progress > 0.001 {
            let mut scope_rows = column![];
            for &(id, label) in SCOPES {
                scope_rows = scope_rows.push(separator()).push(setting(
                    locale.sharing_scope_label(id, label),
                    id,
                    ui_text(t.granted).size(text_xs()).color(cs.muted),
                ));
            }
            network = network.push(
                motion::collapse(permissions_progress, self.permissions, scope_rows).fade(true),
            );
        }
        let paired_count = 1 + backend.clients.iter().filter(|c| !c.pending).count();
        let pending_count = backend.clients.iter().filter(|c| c.pending).count();
        let clients_chevron = if self.collapsed {
            lucide::CHEVRON_RIGHT
        } else {
            lucide::CHEVRON_DOWN
        };
        let mut revoke_others = style::control(t.revoke_others, ButtonStyle::Outline)
            .size(Size::Sm)
            .disabled(paired_count <= 1)
            .on_press_maybe((paired_count > 1).then(|| msg(Message::Confirm(true))));
        if paired_count > 1 {
            revoke_others =
                revoke_others.text_color(|theme| shadcn_iced::tokens(theme).palette.destructive);
        }
        let clients_toggle = style::control_with(
            row![
                clients_chevron.sized(14).color(cs.muted),
                ui_text(t.authorized_clients_title)
                    .size(text_sm())
                    .font(ui_font_medium()),
                ui_text(locale.authorized_clients_summary(paired_count, pending_count))
                    .size(text_xs())
                    .color(cs.muted),
            ]
            .spacing(8)
            .align_y(Center),
            ButtonStyle::Plain,
        )
        .size(Size::Sm)
        .padding([rem(0.25), rem(0.35)])
        .on_press(msg(Message::ToggleClients));
        let clients_actions = row![
            style::control_with(
                row![
                    lucide::PLUG.sized(13).color(cs.muted),
                    ui_text(t.use_in_another_app_mcp).size(text_xs()),
                ]
                .spacing(6)
                .align_y(Center),
                ButtonStyle::Outline,
            )
            .size(Size::Sm)
            .on_press(msg(Message::McpDialog(true))),
            revoke_others,
            style::control_with(
                row![
                    lucide::PLUS.sized(13),
                    ui_text(t.create_link)
                        .size(text_xs())
                        .font(ui_font_medium()),
                ]
                .spacing(5)
                .align_y(Center),
                ButtonStyle::Primary,
            )
            .size(Size::Sm)
            .on_press(msg(Message::Form(true))),
        ]
        .spacing(6)
        .align_y(Center);
        let clients_header = container(
            row![clients_toggle, Space::new().width(Fill), clients_actions]
                .spacing(rem(0.75))
                .align_y(Center),
        )
        .id(navigation::row_id("Authorized clients"))
        .padding([rem(0.625), rem(0.875)])
        .width(Fill);
        let mut clients = column![clients_header];
        let clients_open = !self.collapsed;
        let clients_progress = self
            .clients_spring
            .effective(if clients_open { 1.0 } else { 0.0 })
            .clamp(0.0, 1.0);
        if clients_open || clients_progress > 0.001 {
            let mut client_rows = column![
                separator(),
                setting(
                    t.ice_code_desktop,
                    locale.desktop_client_detail(SCOPES.len()),
                    ui_text(t.this_device).size(text_xs()).color(cs.muted),
                )
            ];
            for client in backend.clients {
                let matching_link = self
                    .links
                    .iter()
                    .find(|link| client.pending && link.id == client.id);
                let panel = self.share.as_ref().filter(|panel| panel.id == client.id);
                let mut detail = if client.pending {
                    t.pending_pairing_link.into()
                } else {
                    locale.peer_client_detail(&client.peer, client.scopes.len())
                };
                if let Some(expiry) = locale.access_expiry(client.expires) {
                    detail.push('\n');
                    detail.push_str(&expiry);
                }
                client_rows = client_rows.push(separator()).push(setting(
                    if client.label.is_empty() {
                        t.unnamed_client
                    } else {
                        &client.label
                    },
                    detail,
                    row![
                        matching_link.map(|link| pairing::actions(link, sharing, panel)),
                        outline_button(t.revoke, Message::Revoke(Some(client.id.clone())))
                    ]
                    .spacing(6)
                    .align_y(Center),
                ));
                if let Some((link, panel)) = matching_link.zip(panel) {
                    client_rows = client_rows.push(panel.view(link, sharing, cs));
                }
            }
            clients = clients
                .push(motion::collapse(clients_progress, clients_open, client_rows).fade(true));
        }
        let mut body = column![
            group_with_icon(
                sharing.label,
                lucide::MONITOR.sized(16).color(cs.text),
                sharing.label,
                network,
            ),
            card(clients),
        ]
        .spacing(20);
        if let Some(error) = self.error.as_ref().or(backend.sharing_error) {
            body = body.push(ui_text(error).size(text_xs()).color(cs.danger));
        }
        body.into()
    }
    pub(super) fn overlay<'a>(
        &'a self,
        base: Element<'a, SettingsMessage>,
        backend: &Context<'a>,
        cs: Colors,
        height: f32,
    ) -> Element<'a, SettingsMessage> {
        let locale = i18n::current();
        let t = locale.settings();
        let common = locale.common();
        if let Some(form) = &self.public_origin_form
            && let Some(sharing) = &backend.sharing
        {
            let mut fields = column![
                ui_text(t.public_origin_warning)
                    .size(text_sm())
                    .color(cs.danger),
                ui_text(t.public_origin_proxy)
                    .size(text_xs())
                    .color(cs.muted),
                text(format!("http://{}", sharing.local_address))
                    .font(font::mono())
                    .size(text_sm()),
                ui_text(t.public_origin_title).size(text_sm()),
                input("https://ice.example.com:8443", &form.address)
                    .on_input(|v| msg(Message::PublicAddress(v))),
            ]
            .spacing(8)
            .width(Fill);
            if let Some(origin) = PublicOrigin::parse(&form.address) {
                fields = fields
                    .push(ui_text(t.public_origin_repeat).size(text_sm()))
                    .push(
                        text(origin.as_str().to_owned())
                            .font(font::mono())
                            .size(text_sm()),
                    )
                    .push(input("", &form.repeated).on_input(|v| msg(Message::RepeatAddress(v))))
                    .push(
                        checkbox(form.accepted)
                            .label(t.public_origin_accept)
                            .on_toggle(|on| msg(Message::AcceptPublicRisk(on))),
                    );
            } else if !form.address.is_empty() {
                fields = fields.push(
                    ui_text(t.public_origin_invalid)
                        .size(text_xs())
                        .color(cs.danger),
                );
            }
            if let Some(error) = &self.error {
                fields = fields.push(ui_text(error).size(text_xs()).color(cs.danger));
            }
            let ready = form.confirmed().is_some();
            return dialog(base, true)
                .title(t.public_origin_prompt)
                .width(520.0)
                .on_close(msg(Message::PublicOriginForm(false)))
                .content(crate::scrolling::vertical(fields, |scroll| {
                    scroll.height((height - 190.0).clamp(90.0, 410.0))
                }))
                .footer(
                    row![
                        outline_button(common.cancel, Message::PublicOriginForm(false)),
                        style::control(t.public_origin_confirm, ButtonStyle::Destructive)
                            .size(Size::Sm)
                            .disabled(!ready)
                            .on_press_maybe(ready.then(|| msg(Message::TrustPublicOrigin))),
                    ]
                    .spacing(8),
                )
                .into();
        }
        if let Some(enabling) = self.pending_network {
            let (title, description, confirm_label, confirm_style) = if enabling {
                (
                    t.enable_network_title,
                    t.enable_network_desc,
                    t.enable_network_confirm,
                    ButtonStyle::Primary,
                )
            } else {
                (
                    t.disable_network_title,
                    t.disable_network_desc,
                    t.disable_network_confirm,
                    ButtonStyle::Destructive,
                )
            };
            return dialog(base, true)
                .title(title)
                .description(description)
                .width(440.0)
                .on_close(msg(Message::CancelNetwork))
                .footer(
                    row![
                        outline_button(common.cancel, Message::CancelNetwork),
                        style::control(confirm_label, confirm_style)
                            .size(Size::Sm)
                            .on_press(msg(Message::ConfirmNetwork)),
                    ]
                    .spacing(8),
                )
                .into();
        }
        if self.mcp_dialog {
            let mcp_url = backend
                .sharing
                .as_ref()
                .map(|s| format!("http://{}/mcp", s.address))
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
                        outline_button(common.close, Message::McpDialog(false)),
                        outline_button(t.copy_url, Message::Copy(mcp_url)),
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
                        outline_button(common.cancel, Message::Confirm(false)),
                        style::control(t.revoke_others, ButtonStyle::Destructive)
                            .size(Size::Sm)
                            .on_press(msg(Message::Revoke(None))),
                    ]
                    .spacing(8),
                )
                .into();
        }
        if !self.form {
            return base;
        }
        let mut durations = row![].spacing(6);
        for lifetime in SessionLifetime::ALL {
            let variant = if self.lifetime == lifetime {
                ButtonStyle::Selected
            } else {
                ButtonStyle::Outline
            };
            durations = durations.push(
                style::control(locale.device_access_days(lifetime.days()), variant)
                    .width(Fill)
                    .size(Size::Sm)
                    .on_press(msg(Message::Lifetime(lifetime))),
            );
        }
        let mut fields = column![
            ui_text(t.client_label_optional).size(text_sm()),
            input(t.device_name_placeholder, &self.label).on_input(|v| msg(Message::Label(v))),
            ui_text(t.device_access_duration).size(text_sm()),
            durations,
            ui_text(t.environment_scope).size(text_sm()),
        ]
        .spacing(8);
        if let Some(sharing) = &backend.sharing {
            fields = fields.push(
                checkbox(self.include_local)
                    .label(format!("{} · {}", t.sharing_host, sharing.label))
                    .on_toggle(|on| msg(Message::IncludeLocal(on))),
            );
            for entry in &sharing.environments {
                let id = entry.id;
                fields = fields.push(
                    checkbox(self.environments.contains(&id))
                        .label(entry.name.clone())
                        .on_toggle(move |on| msg(Message::IncludeEnvironment(id, on))),
                );
            }
        }
        let available = backend.sharing.as_ref().is_some_and(|sharing| {
            self.environments
                .iter()
                .all(|id| sharing.environments.iter().any(|env| env.id == *id))
        });
        let has_environment = self.include_local || !self.environments.is_empty();
        if !available {
            fields = fields.push(
                ui_text(t.environment_offline)
                    .size(text_xs())
                    .color(cs.danger),
            );
        } else if !has_environment {
            fields = fields.push(
                ui_text(t.select_environment)
                    .size(text_xs())
                    .color(cs.danger),
            );
        }
        fields = fields.push(ui_text(t.permissions_title).size(text_sm()));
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
        let can_create = available
            && has_environment
            && !self.scopes.is_empty()
            && self.label.chars().count() <= 160;
        dialog(base, true)
            .title(t.create_pairing_link_title)
            .description(t.create_pairing_link_desc)
            .width(480.0)
            .on_close(msg(Message::Form(false)))
            .content(crate::scrolling::vertical(fields, |scroll| {
                scroll.height((height - 210.0).clamp(90.0, 400.0))
            }))
            .footer(
                row![
                    outline_button(common.cancel, Message::Form(false)),
                    style::control(t.create_link, ButtonStyle::Primary)
                        .size(Size::Sm)
                        .disabled(!can_create)
                        .on_press_maybe(can_create.then(|| msg(Message::Create))),
                ]
                .spacing(8),
            )
            .into()
    }
}
