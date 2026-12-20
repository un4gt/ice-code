use super::*;
use ice::provider::{
    AuthStatus, ProviderCatalogs, UsageLimits,
    antigravity::{Action as Operation, SignIn},
    instance::{AntigravityAuth, Variable},
};
use iced::widget::column;
use std::collections::BTreeMap;
use std::time::Duration;
use uuid::Uuid;

#[derive(Clone, Default)]
pub struct Response(String);
impl std::fmt::Debug for Response {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sign-in response")
    }
}

#[derive(Clone, Debug)]
pub enum Message {
    Run(String, Operation),
    RefreshQuota(String, Option<Box<UsageLimits>>),
    QuotaSyncTimeout(String, Uuid),
    Confirm(String, Option<Operation>),
    Input(String, Response),
    Open(String),
    CopyUrl(String),
    Finished(String, Uuid, Result<Option<SignIn>, String>),
}

#[derive(Default)]
pub(super) struct Editor(BTreeMap<String, State>);
#[derive(Default)]
struct State {
    pending: Option<(Uuid, Operation)>,
    quota: Option<quota::Refresh>,
    flow: Option<SignIn>,
    copied: bool,
    response: Response,
    confirmation: Option<Operation>,
}
impl State {
    fn busy(&self) -> bool {
        self.pending.is_some() || self.quota.as_ref().is_some_and(quota::Refresh::pending)
    }
}

pub struct Request {
    id: String,
    ticket: Uuid,
    operation: Operation,
    remote: Option<remote::Remote>,
}
impl Request {
    pub async fn execute(
        self,
        local: impl AsyncFnOnce(&str, Operation) -> io::Result<Option<SignIn>>,
    ) -> Message {
        let result: io::Result<Option<SignIn>> = async {
            if let Some(remote) = self.remote {
                let request = remote.request(
                    "server.antigravityAction",
                    serde_json::json!({"instanceId":self.id,"action":self.operation}),
                );
                let value = if matches!(self.operation, Operation::RefreshQuota) {
                    // The generic action timeout also covers long runtime installs.
                    tokio::time::timeout(Duration::from_secs(165), request)
                        .await
                        .map_err(|_| {
                            io::Error::new(io::ErrorKind::TimedOut, i18n::providers().quota_timeout)
                        })??
                } else {
                    request.await?
                };
                Ok(serde_json::from_value(value)?)
            } else {
                local(&self.id, self.operation).await
            }
        }
        .await;
        Message::Finished(self.id, self.ticket, result.map_err(|e| e.to_string()))
    }
}

fn validated_sign_in_url(raw: &str) -> io::Result<url::Url> {
    let url = url::Url::parse(raw).map_err(|_| io::Error::other("Invalid Google sign-in URL"))?;
    if url.scheme() != "https"
        || url.host_str() != Some("accounts.google.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(io::Error::other("Invalid Google sign-in URL"));
    }
    Ok(url)
}

impl Editor {
    pub(super) fn sync(&mut self, providers: &ProviderCatalogs) {
        for (id, state) in &mut self.0 {
            let Some(refresh) = &mut state.quota else {
                continue;
            };
            let Some(provider) = providers.get(id) else {
                state.quota = None;
                continue;
            };
            let runtime = &provider.runtime;
            if !refresh.observe(
                runtime.usage_limits.as_ref(),
                runtime.usage_status.as_deref(),
            ) {
                state.quota = None;
            }
        }
    }

    pub(super) fn dismiss(&mut self) -> bool {
        let mut dismissed = false;
        for state in self.0.values_mut() {
            if state.confirmation.take().is_some() {
                dismissed = true;
            }
        }
        dismissed
    }

    pub(super) fn has_confirmation(&self) -> bool {
        self.0.values().any(|state| state.confirmation.is_some())
    }

    pub(super) fn confirmation_dialog<'a>(
        &self,
        base: Element<'a, SettingsMessage>,
    ) -> Element<'a, SettingsMessage> {
        let Some((id, state, operation)) = self
            .0
            .iter()
            .find_map(|(id, state)| state.confirmation.as_ref().map(|op| (id, state, op)))
        else {
            return base;
        };
        let t = i18n::providers();
        let common = i18n::common();
        let title = match operation {
            Operation::RemoveRuntime => t.uninstall,
            Operation::Logout => t.sign_out,
            _ if id == "antigravity" => t.reset_instance,
            _ => t.remove_instance,
        };
        let description = match operation {
            Operation::RemoveRuntime => t.confirm_uninstall_runtime,
            Operation::Logout => t.confirm_sign_out_instance,
            _ => t.confirm_remove_instance,
        };
        let cancel = event(Message::Confirm(id.clone(), None));
        let busy = state.busy();
        dialog(base, true)
            .title(title)
            .description(description)
            .on_close(cancel.clone())
            .footer(
                row![
                    style::control(common.cancel, ButtonStyle::Outline).on_press(cancel),
                    style::control(t.confirm_action, ButtonStyle::Destructive).on_press_maybe(
                        (!busy).then(|| event(Message::Run(id.clone(), operation.clone())))
                    ),
                ]
                .spacing(8),
            )
            .into()
    }

    fn run(
        &mut self,
        id: String,
        operation: Operation,
        remote: Option<remote::Remote>,
        before: Option<Box<UsageLimits>>,
    ) -> Action {
        let state = self.0.entry(id.clone()).or_default();
        if state.busy() && !matches!(operation, Operation::CancelInstall) {
            return Action::None;
        }
        let ticket = Uuid::new_v4();
        if matches!(operation, Operation::RefreshQuota) {
            state.quota = Some(quota::Refresh::new(ticket, before));
        } else {
            state.quota = None;
            state.pending = Some((ticket, operation.clone()));
            state.confirmation = None;
            state.copied = false;
            state.response = Response::default();
        }
        Action::Antigravity(Request {
            id,
            ticket,
            remote,
            operation,
        })
    }

    pub(super) fn update(
        &mut self,
        event: Message,
        remote_selected: bool,
        remote: Option<&remote::Remote>,
    ) -> io::Result<Action> {
        let target = || {
            if remote_selected {
                remote
                    .cloned()
                    .map(Some)
                    .ok_or_else(|| io::Error::other("Remote environment unavailable"))
            } else {
                Ok(None)
            }
        };
        match event {
            Message::Input(id, value) => self.0.entry(id).or_default().response = value,
            Message::Open(id) => {
                if let Some(flow) = self.0.get(&id).and_then(|s| s.flow.as_ref()) {
                    let url = validated_sign_in_url(&flow.url)?;
                    open::that_detached(url.as_str())?;
                }
            }
            Message::CopyUrl(id) => {
                if let Some(state) = self.0.get_mut(&id)
                    && let Some(flow) = state.flow.as_ref()
                {
                    let url = validated_sign_in_url(&flow.url)?;
                    state.copied = true;
                    return Ok(Action::Task(iced::clipboard::write(url.to_string())));
                }
            }
            Message::Confirm(id, confirmation) => {
                if confirmation.is_some() {
                    self.dismiss();
                }
                self.0.entry(id).or_default().confirmation = confirmation;
            }
            Message::RefreshQuota(id, before) => {
                return Ok(self.run(id, Operation::RefreshQuota, target()?, before));
            }
            Message::QuotaSyncTimeout(id, ticket) => {
                if let Some(refresh) = self.0.get_mut(&id).and_then(|s| s.quota.as_mut()) {
                    refresh.sync_timeout(ticket);
                }
            }
            Message::Run(id, operation) => {
                return Ok(self.run(id, operation, target()?, None));
            }
            Message::Finished(id, ticket, result) => {
                let Some(state) = self.0.get_mut(&id) else {
                    return Ok(Action::None);
                };
                if let Some(refresh) = &mut state.quota
                    && refresh.ticket == ticket
                {
                    refresh.finished(result.map(|_| ()));
                    if refresh.pending() {
                        return Ok(Action::Task(iced::Task::perform(
                            async { tokio::time::sleep(Duration::from_secs(10)).await },
                            move |_| self::event(Message::QuotaSyncTimeout(id.clone(), ticket)),
                        )));
                    }
                    return Ok(Action::None);
                }
                if !state.pending.as_ref().is_some_and(|(id, _)| *id == ticket) {
                    return Ok(Action::None);
                }
                state.pending = None;
                state.flow = None;
                state.copied = false;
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
    let t = i18n::providers();
    let selected = draft.instance_settings.as_ref().map(|s| s.antigravity_auth);
    let draft = draft.clone();
    setting(
        t.auth_title,
        t.auth_desc,
        select(selected, move |auth| {
            launch::edit(&draft, |s| s.antigravity_auth = auth)
        })
        .option(AntigravityAuth::GoogleAccount, t.google_account)
        .option(AntigravityAuth::GeminiApiKey, t.gemini_api_key)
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
    let locale = i18n::current();
    let t = locale.providers();
    let common = locale.common();
    let id = &draft.id;
    let state = editor.0.get(id);
    let active = writable && saved && state.is_none_or(|s| !s.busy());
    let button = |label: &'static str, e| {
        style::control(label, ButtonStyle::Quiet).on_press_maybe(active.then_some(event(e)))
    };
    let mut content = column![auth_selector(draft, writable)];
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
                t.replace_saved_key
            } else {
                t.enter_key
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
        let clear = style::control(common.clear, ButtonStyle::Quiet).on_press_maybe(
            (configured && writable).then(|| {
                launch::edit(draft, |s| {
                    s.environment
                        .retain(|v| !v.name.eq_ignore_ascii_case("GEMINI_API_KEY"))
                })
            }),
        );
        content = content.push(detail_row(
            t.gemini_api_key,
            Some(
                if configured {
                    t.key_configured
                } else {
                    t.key_required
                }
                .into(),
            ),
            Some(row![field, clear].spacing(6).into()),
            cs,
        ));
    } else if let Some(flow) = state.and_then(|s| s.flow.as_ref()) {
        let value = state.map_or("", |s| s.response.0.as_str());
        let copied = state.is_some_and(|s| s.copied);
        let instance = id.clone();
        let copy_icon = if copied { lucide::CHECK } else { lucide::COPY };
        let copy_label = if copied {
            t.sign_in_link_copied
        } else {
            t.copy_sign_in_link
        };
        let open_btn = style::control(t.open_google_sign_in, ButtonStyle::Outline)
            .on_press_maybe(active.then(|| event(Message::Open(id.clone()))));
        let copy_btn = style::control_with(
            row![
                copy_icon.sized(13),
                style::ui_text(copy_label).size(style::text_size()),
            ]
            .spacing(5)
            .align_y(Center),
            if copied {
                ButtonStyle::Selected
            } else {
                ButtonStyle::Outline
            },
        )
        .on_press_maybe(active.then(|| event(Message::CopyUrl(id.clone()))));
        content = content
            .push(detail_row(
                t.google_sign_in,
                None,
                Some(row![open_btn, copy_btn].spacing(6).align_y(Center).into()),
                cs,
            ))
            .push(detail_row(
                t.auth_response,
                None,
                Some(
                    input(t.paste_code_or_url, value)
                        .secure(true)
                        .on_input(move |v| event(Message::Input(instance.clone(), Response(v))))
                        .into(),
                ),
                cs,
            ))
            .push(
                container(
                    row![
                        style::control(t.cancel_sign_in, ButtonStyle::Outline).on_press_maybe(
                            active.then(|| event(Message::Run(
                                id.clone(),
                                Operation::Cancel {
                                    flow: flow.flow.clone()
                                }
                            )))
                        ),
                        style::control(t.complete_sign_in, ButtonStyle::Primary).on_press_maybe(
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
                )
                .padding([6, 16]),
            );
    } else if catalog.installed {
        let signed_in = catalog.runtime.auth == AuthStatus::Authenticated;
        content = content.push(detail_row(
            t.google_account,
            (signed_in && catalog.runtime.environment_auth).then(|| t.using_env_agy_login.into()),
            (!(signed_in && catalog.runtime.environment_auth)).then(|| {
                row![
                    button(
                        if signed_in {
                            t.switch_account
                        } else {
                            t.sign_in
                        },
                        Message::Run(id.clone(), Operation::Login)
                    ),
                    signed_in.then(|| button(
                        t.sign_out,
                        Message::Confirm(id.clone(), Some(Operation::Logout))
                    ))
                ]
                .spacing(6)
                .into()
            }),
            cs,
        ));
    }
    let limits = catalog.runtime.usage_limits.as_ref();
    let quota_refresh =
        (settings.antigravity_auth == AntigravityAuth::GoogleAccount).then(|| quota::Control {
            refresh: state.and_then(|s| s.quota.as_ref()),
            on_press: active.then(|| {
                event(Message::RefreshQuota(
                    id.clone(),
                    limits.cloned().map(Box::new),
                ))
            }),
        });
    if let Some(quota_view) = quota::view(
        limits,
        catalog.runtime.usage_status.as_deref(),
        quota_refresh,
        cs,
    ) {
        content = content.push(quota_view);
    }
    let managed = catalog.runtime.managed_runtime;
    if let Some(bytes) = catalog.runtime.install_bytes {
        content = content.push(detail_row(
            t.installing_antigravity,
            Some(locale.downloaded_mib(bytes / (1024 * 1024))),
            Some(
                style::control(t.cancel_download, ButtonStyle::Quiet)
                    .on_press(event(Message::Run(id.clone(), Operation::CancelInstall)))
                    .into(),
            ),
            cs,
        ));
    } else if managed || catalog.runtime.runtime_missing {
        content = content.push(detail_row(
            t.managed_runtime,
            catalog.runtime.discovery_source.clone(),
            Some(
                row![
                    button(
                        if managed {
                            t.update_or_repair
                        } else {
                            t.install_antigravity
                        },
                        Message::Run(id.clone(), Operation::Install)
                    ),
                    managed.then(|| button(
                        t.uninstall,
                        Message::Confirm(id.clone(), Some(Operation::RemoveRuntime))
                    ))
                ]
                .spacing(6)
                .into(),
            ),
            cs,
        ));
    } else if let Some(source) = &catalog.runtime.discovery_source {
        content = content.push(detail_row(t.runtime_source, Some(source.clone()), None, cs));
    }
    let reset = if id == "antigravity" {
        t.reset_instance
    } else {
        t.remove_instance
    };
    let refreshing = state.is_some_and(|s| {
        matches!(
            s.pending.as_ref().map(|(_, op)| op),
            Some(Operation::Refresh)
        )
    });
    content = content.push(detail_row(
        t.instance_title,
        None,
        Some(
            row![
                style::control(
                    if refreshing {
                        t.refreshing_instance
                    } else {
                        t.refresh_instance
                    },
                    ButtonStyle::Outline
                )
                .on_press_maybe(
                    active.then(|| event(Message::Run(id.clone(), Operation::Refresh)))
                ),
                style::control(reset, ButtonStyle::Outline).on_press_maybe(active.then(|| {
                    event(Message::Confirm(
                        id.clone(),
                        Some(Operation::RemoveInstance),
                    ))
                }))
            ]
            .spacing(6)
            .into(),
        ),
        cs,
    ));
    content.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn quota_refresh_rejects_duplicates_and_ignores_old_replies() -> io::Result<()> {
        let mut editor = Editor::default();
        let refresh = || Message::RefreshQuota("agy".into(), None);
        let Action::Antigravity(request) = editor.update(refresh(), false, None)? else {
            return Err(io::Error::other("Missing quota request"));
        };
        let ticket = request.ticket;
        assert!(matches!(
            editor.update(refresh(), false, None)?,
            Action::None
        ));
        assert!(matches!(
            editor.update(Message::Run("agy".into(), Operation::Refresh), false, None)?,
            Action::None
        ));
        let failed = request
            .execute(async |id, operation| {
                assert_eq!(id, "agy");
                assert!(matches!(operation, Operation::RefreshQuota));
                Err(io::Error::other("offline"))
            })
            .await;
        let _ = editor.update(failed, false, None)?;
        let Action::Antigravity(retry) = editor.update(refresh(), false, None)? else {
            return Err(io::Error::other("Retry disabled after failure"));
        };
        assert_ne!(ticket, retry.ticket);
        let _ = editor.update(
            Message::Finished("agy".into(), ticket, Ok(None)),
            false,
            None,
        )?;
        let _ = editor.update(Message::QuotaSyncTimeout("agy".into(), ticket), false, None)?;
        assert!(editor.0["agy"].busy());
        let _ = editor.update(
            Message::Finished("agy".into(), retry.ticket, Ok(None)),
            false,
            None,
        )?;
        assert!(editor.0["agy"].busy());
        let _ = editor.update(
            Message::QuotaSyncTimeout("agy".into(), retry.ticket),
            false,
            None,
        )?;
        assert!(!editor.0["agy"].busy());
        Ok(())
    }

    #[test]
    fn copy_sign_in_url_validates_host_and_marks_copied() -> Result<(), Box<dyn std::error::Error>>
    {
        let mut editor = Editor::default();
        let ticket = Uuid::new_v4();
        editor.0.insert(
            "agy-1".into(),
            State {
                pending: Some((ticket, Operation::Login)),
                ..Default::default()
            },
        );
        let _ = editor.update(
            Message::Finished(
                "agy-1".into(),
                ticket,
                Ok(Some(SignIn {
                    flow: "f1".into(),
                    url: "https://accounts.google.com/o/oauth2/v2/auth?state=abc".into(),
                })),
            ),
            false,
            None,
        )?;

        let action = editor.update(Message::CopyUrl("agy-1".into()), false, None)?;
        assert!(matches!(action, Action::Task(_)));
        assert!(editor.0.get("agy-1").is_some_and(|s| s.copied));

        editor.0.insert(
            "bad".into(),
            State {
                flow: Some(SignIn {
                    flow: "f2".into(),
                    url: "https://evil.example.com/auth".into(),
                }),
                ..Default::default()
            },
        );
        assert!(
            editor
                .update(Message::CopyUrl("bad".into()), false, None)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn remove_instance_confirmation_tracks_modal_and_dismisses()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut editor = Editor::default();
        assert!(!editor.has_confirmation());
        let _ = editor.update(
            Message::Confirm("agy-1".into(), Some(Operation::RemoveInstance)),
            false,
            None,
        )?;
        assert!(editor.has_confirmation());
        assert!(editor.dismiss());
        assert!(!editor.has_confirmation());
        Ok(())
    }
}
