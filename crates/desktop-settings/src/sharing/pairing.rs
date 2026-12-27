use std::{cell::OnceCell, net::SocketAddr};

use ice::sharing::{PairingLink, PublicOrigin};
use ice_ui::{Element, select::select};
use iced::{
    Center, Color, Fill,
    widget::{column, container, qr_code, row},
};
use shadcn_iced::{button::Size, icon::lucide};

use super::{
    ButtonStyle, Colors, Info, Message, SettingsMessage, i18n, msg, outline_button, rem, style,
    text_xs, ui_text,
};

// Keep the credential out of the address selector and Debug-formatted messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Direct(SocketAddr),
    Public(PublicOrigin),
}

impl Target {
    fn preferred(info: &Info<'_>) -> Self {
        if !info.address.ip().is_loopback() {
            return Self::Direct(info.address);
        }
        if let Some(endpoint) = info
            .endpoints
            .iter()
            .find(|e| !e.address.ip().is_loopback())
        {
            return Self::Direct(endpoint.address);
        }
        info.public_origin
            .clone()
            .map(Self::Public)
            .unwrap_or(Self::Direct(info.address))
    }

    pub(super) fn url(&self, link: &PairingLink) -> String {
        match self {
            Self::Direct(address) => link.url(*address),
            Self::Public(origin) => link.public_url(origin),
        }
    }

    fn copy_button(&self, link: &PairingLink) -> Element<'static, SettingsMessage> {
        let t = i18n::settings();
        let label = match self {
            Self::Direct(_) => t.copy_link,
            Self::Public(_) => t.copy_public_link,
        };
        outline_button(label, Message::CopyPairing(link.id.clone(), self.clone()))
    }
}

struct Selection {
    target: Target,
    code: Option<Result<qr_code::Data, qr_code::Error>>,
}

impl Selection {
    fn new(link: &PairingLink, target: Target) -> Self {
        let local = matches!(&target, Target::Direct(address) if address.ip().is_loopback());
        let code = (!local).then(|| qr_code::Data::new(target.url(link)));
        Self { target, code }
    }
}

pub(super) struct Panel {
    pub(super) id: String,
    // The initial endpoint is available in the view. Keep the encoded grid across redraws.
    selection: OnceCell<Selection>,
}

impl Panel {
    pub(super) fn reset_target(&mut self) {
        self.selection.take();
    }

    pub(super) fn new(link: &PairingLink, target: Option<Target>) -> Self {
        Self {
            id: link.id.clone(),
            selection: target
                .map(|target| OnceCell::from(Selection::new(link, target)))
                .unwrap_or_default(),
        }
    }

    pub(super) fn view<'a>(
        &'a self,
        link: &'a PairingLink,
        info: &Info<'_>,
        cs: Colors,
    ) -> Element<'a, SettingsMessage> {
        let t = i18n::settings();
        let selected = self
            .selection
            .get_or_init(|| Selection::new(link, Target::preferred(info)));
        let mut addresses = select(Some(selected.target.clone()), move |target| {
            msg(Message::Share(link.id.clone(), Some(target)))
        });
        if info.endpoints.is_empty() {
            addresses = addresses.option(
                Target::Direct(info.address),
                format!("http://{}", info.address),
            );
        }
        for endpoint in &info.endpoints {
            let name = if endpoint.address.ip().is_loopback() {
                t.this_machine
            } else if endpoint.label.is_empty() {
                t.local_network
            } else {
                &endpoint.label
            };
            addresses = addresses.option(
                Target::Direct(endpoint.address),
                format!("{} · {name}", endpoint.address),
            );
        }
        if let Some(origin) = &info.public_origin {
            addresses = addresses.option(Target::Public(origin.clone()), origin.as_str());
        }
        let (hint, code) = match &selected.code {
            Some(Ok(data)) => {
                let grid = qr_code(data).total_size(168).style(|_| qr_code::Style {
                    cell: Color::BLACK,
                    background: Color::WHITE,
                });
                let tile = style::surface(container(grid).padding(12), Color::WHITE, 12.0);
                (t.scan_pairing_link, Some(tile))
            }
            Some(Err(_)) => (t.pairing_qr_error, None),
            None => (t.pairing_local_only, None),
        };
        let controls = column![
            ui_text(hint)
                .size(text_xs())
                .color(cs.muted)
                .line_height(1.5),
            addresses.width(Fill),
            selected.target.copy_button(link),
        ]
        .width(Fill)
        .spacing(rem(0.75));
        container(row![controls, code].spacing(rem(1.5)).align_y(Center))
            .padding([rem(0.75), rem(1.0)])
            .width(Fill)
            .into()
    }
}

pub(super) fn actions(
    link: &PairingLink,
    info: &Info<'_>,
    panel: Option<&Panel>,
) -> Element<'static, SettingsMessage> {
    let t = i18n::settings();
    let (label, toggle) = if panel.is_some() {
        (i18n::current().common().hide, Message::HideShare)
    } else {
        (t.share_pairing_link, Message::Share(link.id.clone(), None))
    };
    let button = style::control_with(
        row![lucide::QR_CODE.sized(14), ui_text(label).size(text_xs())]
            .spacing(5)
            .align_y(Center),
        ButtonStyle::Outline,
    )
    .size(Size::Sm)
    .on_press(msg(toggle));
    if panel.is_some() {
        return button.into();
    }
    row![
        button,
        Target::Direct(info.address).copy_button(link),
        info.public_origin
            .clone()
            .map(|origin| Target::Public(origin).copy_button(link)),
    ]
    .spacing(6)
    .align_y(Center)
    .into()
}
