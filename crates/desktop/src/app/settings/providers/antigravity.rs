use super::*;
use iced::widget::column;
use std::collections::BTreeMap;
use t3coder_core::provider::{
    AuthStatus,
    antigravity::{Action as Operation, SignIn},
    instance::{AntigravityAuth, Variable},
};
use uuid::Uuid;

#[derive(Clone, Default)]
pub(in crate::app) struct Response(String);
impl std::fmt::Debug for Response {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sign-in response")
    }
}

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Run(String, Operation),
    Confirm(String, Option<Operation>),
    Input(String, Response),
    Open(String),
    Finished(String, Uuid, Result<Option<SignIn>, String>),
}

#[derive(Default)]
pub(super) struct Editor(BTreeMap<String, State>);
#[derive(Default)]
struct State {
    pending: Option<Uuid>,
    flow: Option<SignIn>,
    response: Response,
    confirmation: Option<Operation>,
}
pub(in crate::app) struct Request {
    id: String,
    ticket: Uuid,
    operation: Operation,
    remote: Option<remote::Remote>,
}
impl Request {
    pub(in crate::app) async fn execute(self, local: Option<Session>) -> Message {
        let result: io::Result<Option<SignIn>> = async {
            if let Some(remote) = self.remote {
                let value = remote
                    .request(
                        "server.antigravityAction",
                        serde_json::json!({"instanceId":self.id,"action":self.operation}),
                    )
                    .await?;
                Ok(serde_json::from_value(value)?)
            } else {
                let session =
                    local.ok_or_else(|| io::Error::other("Local environment unavailable"))?;
                session.antigravity_action(&self.id, self.operation).await
            }
        }
        .await;
        Message::Finished(self.id, self.ticket, result.map_err(|e| e.to_string()))
    }
}

impl Editor {
    pub(super) fn update(
        &mut self,
        event: Message,
        remote_selected: bool,
        remote: Option<&remote::Remote>,
    ) -> io::Result<Action> {
        match event {
            Message::Input(id, value) => self.0.entry(id).or_default().response = value,
            Message::Open(id) => {
                if let Some(flow) = self.0.get(&id).and_then(|s| s.flow.as_ref()) {
                    let url = url::Url::parse(&flow.url)
                        .map_err(|_| io::Error::other("Invalid Google sign-in URL"))?;
                    if url.scheme() != "https"
                        || url.host_str() != Some("accounts.google.com")
                        || url.port().is_some()
                        || !url.username().is_empty()
                        || url.password().is_some()
                    {
                        return Err(io::Error::other("Invalid Google sign-in URL"));
                    }
                    open::that_detached(url.as_str())?;
                }
            }
            Message::Confirm(id, confirmation) => {
                self.0.entry(id).or_default().confirmation = confirmation
            }
            Message::Run(id, operation) => {
                let remote = if remote_selected {
                    Some(
                        remote
                            .cloned()
                            .ok_or_else(|| io::Error::other("Remote environment unavailable"))?,
                    )
                } else {
                    None
                };
                let state = self.0.entry(id.clone()).or_default();
                if state.pending.is_some() && !matches!(operation, Operation::CancelInstall) {
                    return Ok(Action::None);
                }
                let ticket = Uuid::new_v4();
                state.pending = Some(ticket);
                state.confirmation = None;
                state.response = Response::default();
                return Ok(Action::Antigravity(Request {
                    id,
                    ticket,
                    remote,
                    operation,
                }));
            }
            Message::Finished(id, ticket, result) => {
                let Some(state) = self.0.get_mut(&id).filter(|s| s.pending == Some(ticket)) else {
                    return Ok(Action::None);
                };
                state.pending = None;
                state.flow = None;
                state.flow = result.map_err(io::Error::other)?;
            }
        }
        Ok(Action::None)
    }
}

fn event(m: Message) -> SettingsMessage {
    message(super::Message::Antigravity(m))
}
pub(super) fn auth_selector(draft: &Draft, writable: bool) -> Element<'static, SettingsMessage> {
    let personal = "Google Account";
    let key = "Gemini API key";
    let selected = draft.instance_settings.as_ref().map(|s| {
        if s.antigravity_auth == AntigravityAuth::GeminiApiKey {
            key
        } else {
            personal
        }
    });
    let draft = draft.clone();
    setting(
        "Authentication",
        "Credentials used by this instance.",
        select(selected, move |label| {
            launch::edit(&draft, |s| {
                s.antigravity_auth = if label == key {
                    AntigravityAuth::GeminiApiKey
                } else {
                    AntigravityAuth::GoogleAccount
                };
            })
        })
        .options([personal, key])
        .disabled(!writable),
    )
}

pub(super) fn view(
    catalog: &ProviderCatalog,
    draft: &Draft,
    editor: &Editor,
    writable: bool,
    saved: bool,
    cs: Colors,
) -> Element<'static, SettingsMessage> {
    let Some(settings) = draft.instance_settings.as_ref() else {
        return column![].into();
    };
    let id = &draft.id;
    let state = editor.0.get(id);
    let active = writable && saved && state.is_none_or(|s| s.pending.is_none());
    let button = |label: &'static str, e| {
        style::control(label, ButtonStyle::Quiet).on_press_maybe(active.then_some(event(e)))
    };
    let mut content = column![
        auth_selector(draft, writable),
        button(
            "Refresh instance",
            Message::Run(id.clone(), Operation::Refresh)
        )
    ];
    if settings.antigravity_auth == AntigravityAuth::GeminiApiKey {
        let key = settings
            .environment
            .iter()
            .find(|v| v.name.eq_ignore_ascii_case("GEMINI_API_KEY"));
        let configured =
            key.is_some_and(|v| v.value_redacted || v.secret.is_some() || !v.value.is_empty());
        let edit = draft.clone();
        let field = input(
            if configured {
                "Replace saved key"
            } else {
                "Enter key"
            },
            key.map_or("", |v| v.value.as_str()),
        )
        .secure(true)
        .on_input_maybe(writable.then_some(move |value: String| {
            launch::edit(&edit, |s| {
                s.environment
                    .retain(|v| !v.name.eq_ignore_ascii_case("GEMINI_API_KEY"));
                if !value.is_empty() {
                    s.environment.push(Variable {
                        name: "GEMINI_API_KEY".into(),
                        value,
                        sensitive: true,
                        ..Default::default()
                    });
                }
            })
        }));
        let clear = style::control("Clear", ButtonStyle::Quiet).on_press_maybe(
            (configured && writable).then(|| {
                launch::edit(draft, |s| {
                    s.environment
                        .retain(|v| !v.name.eq_ignore_ascii_case("GEMINI_API_KEY"))
                })
            }),
        );
        content = content.push(detail_row(
            "Gemini API key",
            Some(
                if configured {
                    "Key configured"
                } else {
                    "Key required"
                }
                .into(),
            ),
            Some(row![field, clear].spacing(6).into()),
            cs,
        ));
    } else if let Some(flow) = state.and_then(|s| s.flow.as_ref()) {
        let value = state.map_or("", |s| s.response.0.as_str());
        let instance = id.clone();
        content = content
            .push(detail_row(
                "Google sign-in",
                None,
                Some(button("Open Google sign-in", Message::Open(id.clone())).into()),
                cs,
            ))
            .push(detail_row(
                "Authorization response",
                None,
                Some(
                    input("Paste code or callback URL", value)
                        .secure(true)
                        .on_input(move |v| event(Message::Input(instance.clone(), Response(v))))
                        .into(),
                ),
                cs,
            ))
            .push(
                row![
                    button(
                        "Cancel sign-in",
                        Message::Run(
                            id.clone(),
                            Operation::Cancel {
                                flow: flow.flow.clone()
                            }
                        )
                    ),
                    style::control("Complete sign-in", ButtonStyle::Primary).on_press_maybe(
                        (active && !value.trim().is_empty()).then(|| event(Message::Run(
                            id.clone(),
                            Operation::Complete {
                                flow: flow.flow.clone(),
                                response: value.to_owned()
                            }
                        )))
                    )
                ]
                .spacing(6),
            );
    } else if catalog.installed {
        let signed_in = catalog.runtime.auth == AuthStatus::Authenticated;
        content = content.push(detail_row(
            "Google Account",
            (signed_in && catalog.runtime.environment_auth)
                .then(|| "Using the environment’s agy login".into()),
            (!(signed_in && catalog.runtime.environment_auth)).then(|| {
                row![
                    button(
                        if signed_in {
                            "Switch account"
                        } else {
                            "Sign in"
                        },
                        Message::Run(id.clone(), Operation::Login)
                    ),
                    signed_in.then(|| button(
                        "Sign out",
                        Message::Confirm(id.clone(), Some(Operation::Logout))
                    ))
                ]
                .spacing(6)
                .into()
            }),
            cs,
        ));
    }
    if let Some(status) = catalog.runtime.usage_status.as_ref() {
        content = content.push(detail_row("Quota", Some(status.clone()), None, cs));
    }
    if let Some(limits) = &catalog.runtime.usage_limits {
        for window in &limits.windows {
            let reset = window
                .resets_at
                .as_deref()
                .map(|v| format!(" · resets {v}"))
                .unwrap_or_default();
            content = content.push(detail_row(
                "Quota",
                Some(format!(
                    "{} · {:.0}% remaining{}",
                    window.label,
                    100.0 - window.used_percent,
                    reset
                )),
                None,
                cs,
            ));
        }
    }
    let managed = catalog.runtime.managed_runtime;
    if let Some(bytes) = catalog.runtime.install_bytes {
        content = content.push(detail_row(
            "Installing Antigravity",
            Some(format!("{} MiB downloaded", bytes / (1024 * 1024))),
            Some(
                style::control("Cancel download", ButtonStyle::Quiet)
                    .on_press(event(Message::Run(id.clone(), Operation::CancelInstall)))
                    .into(),
            ),
            cs,
        ));
    } else if managed || catalog.runtime.runtime_missing {
        content = content.push(detail_row(
            "Managed runtime",
            catalog.runtime.discovery_source.clone(),
            Some(
                row![
                    button(
                        if managed {
                            "Update or repair"
                        } else {
                            "Install Antigravity"
                        },
                        Message::Run(id.clone(), Operation::Install)
                    ),
                    managed.then(|| button(
                        "Uninstall",
                        Message::Confirm(id.clone(), Some(Operation::RemoveRuntime))
                    ))
                ]
                .spacing(6)
                .into(),
            ),
            cs,
        ));
    } else if let Some(source) = &catalog.runtime.discovery_source {
        content = content.push(detail_row("Runtime source", Some(source.clone()), None, cs));
    }
    let reset = if id == "antigravity" {
        "Reset instance"
    } else {
        "Remove instance"
    };
    content = content.push(detail_row(
        "Instance",
        None,
        Some(
            button(
                reset,
                Message::Confirm(id.clone(), Some(Operation::RemoveInstance)),
            )
            .into(),
        ),
        cs,
    ));
    if let Some(operation) = state.and_then(|s| s.confirmation.as_ref()) {
        let label = match operation {
            Operation::RemoveRuntime => "Uninstall the shared runtime in this environment?",
            Operation::Logout => "Sign out of this instance?",
            _ => "Remove this instance’s settings and credentials?",
        };
        content = content.push(detail_row(
            "Confirm",
            Some(label.into()),
            Some(
                row![
                    button("Cancel", Message::Confirm(id.clone(), None)),
                    button("Confirm", Message::Run(id.clone(), operation.clone()))
                ]
                .spacing(6)
                .into(),
            ),
            cs,
        ));
    }
    if state.is_some_and(|s| s.pending.is_some()) {
        content = content.push(detail_row(
            "Operation",
            Some("In progress…".into()),
            None,
            cs,
        ));
    }
    content.into()
}
