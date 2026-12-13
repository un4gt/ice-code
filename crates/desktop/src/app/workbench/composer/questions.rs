use std::{collections::BTreeMap, fmt};

use ice::orchestration::{
    LinkRequest, LinkRequestStatus, PendingQuestion, RunStatus, SecretRequest, SecretStatus,
    Thread, ThreadHandoffState,
};
use ice_code_server::local::{HandoffDecision, LinkDecision, SecretAnswer};
use ice_ui::input::input;
use iced::{
    Alignment, Center, Element, Fill, Padding, Task,
    alignment::Horizontal,
    widget::{Space, column, container, row, text},
};
use serde_json::json;
use shadcn_iced::{button::Size, icon::lucide};
use uuid::Uuid;

use super::Context;
use crate::app::{
    backend, i18n, motion, scrolling,
    style::{self, ButtonStyle, Colors, Radius, ShadowLevel},
};

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Edit {
        request: Uuid,
        question: String,
        answer: AnswerText,
    },
    Send(Uuid),
    Toggle {
        request: Uuid,
        question: String,
        answer: AnswerText,
    },
    Decline(Uuid),
    OpenUrl(Uuid),
    Sent {
        request: Uuid,
        error: Option<String>,
    },
}

#[derive(Clone)]
pub(in crate::app) struct AnswerText(String);

impl fmt::Debug for AnswerText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[private]")
    }
}

enum Request<'a> {
    Secret(&'a SecretRequest),
    Question(&'a PendingQuestion),
    Link(&'a LinkRequest),
    Handoff(&'a ThreadHandoffState),
}

impl Request<'_> {
    fn id(&self) -> Uuid {
        match self {
            Self::Secret(request) => request.id,
            Self::Question(request) => request.id,
            Self::Link(request) => Uuid::new_v5(&Uuid::NAMESPACE_OID, request.id.as_bytes()),
            Self::Handoff(handoff) => Uuid::new_v5(
                &Uuid::NAMESPACE_OID,
                format!("handoff:{}", handoff.proposed_at).as_bytes(),
            ),
        }
    }

    fn snapshot(&self) -> CachedRequest {
        match self {
            Self::Secret(request) => CachedRequest::Secret((*request).clone()),
            Self::Question(request) => CachedRequest::Question((*request).clone()),
            Self::Link(request) => CachedRequest::Link((*request).clone()),
            Self::Handoff(handoff) => CachedRequest::Handoff((*handoff).clone()),
        }
    }
}

enum CachedRequest {
    Secret(SecretRequest),
    Question(PendingQuestion),
    Link(LinkRequest),
    Handoff(ThreadHandoffState),
}

impl CachedRequest {
    fn id(&self) -> Uuid {
        self.as_ref().id()
    }

    fn as_ref(&self) -> Request<'_> {
        match self {
            Self::Secret(request) => Request::Secret(request),
            Self::Question(request) => Request::Question(request),
            Self::Link(request) => Request::Link(request),
            Self::Handoff(handoff) => Request::Handoff(handoff),
        }
    }
}

pub(super) struct Panel {
    request: Option<Uuid>,
    answers: BTreeMap<String, String>,
    choices: BTreeMap<String, Vec<String>>,
    sending: bool,
    error: Option<String>,
    cached: Option<CachedRequest>,
    spring: motion::Spring,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            request: None,
            answers: BTreeMap::new(),
            choices: BTreeMap::new(),
            sending: false,
            error: None,
            cached: None,
            spring: motion::Spring::settled(0.0, motion::SpringParams::SNAPPY),
        }
    }
}

impl Panel {
    pub(super) fn is_animating(&self) -> bool {
        self.spring.is_active()
    }

    pub(super) fn advance_motion(&mut self, dt: f32) {
        if !self.spring.step(dt) && self.spring.target() == 0.0 {
            self.cached = None;
        }
    }

    pub(super) fn sync(&mut self, thread: Option<&Thread>) {
        if let Some(next) = pending(thread) {
            let id = next.id();
            let opening = self.request.is_none() || self.spring.target() < 0.5;
            if self.request != Some(id) {
                self.request = Some(id);
                self.answers.clear();
                match next {
                    Request::Link(link) => {
                        if let Some(url) = &link.url {
                            self.answers.insert("address".into(), url.clone());
                        }
                    }
                    Request::Handoff(handoff) => {
                        if let Some(env_id) = &handoff.environment_id {
                            self.answers.insert("environmentId".into(), env_id.clone());
                        }
                        if let Some(project_id) = &handoff.project_id {
                            self.answers.insert("projectId".into(), project_id.clone());
                        }
                    }
                    _ => {}
                }
                self.choices.clear();
                self.sending = false;
                self.error = None;
            }
            if self.cached.as_ref().is_none_or(|cached| cached.id() != id) {
                self.cached = Some(next.snapshot());
            }
            if opening {
                self.spring.animate_to(1.0);
            }
        } else {
            if self.request.is_some() {
                self.request = None;
                self.answers.clear();
                self.choices.clear();
                self.sending = false;
                self.error = None;
            }
            if self.cached.is_some() {
                self.spring.animate_to(0.0);
                if !self.spring.is_active() {
                    self.cached = None;
                }
            }
        }
    }

    pub(super) fn update(
        &mut self,
        message: Message,
        context: Option<&Context<'_>>,
    ) -> Task<Message> {
        match message {
            Message::Edit {
                request,
                question,
                answer,
            } if self.request == Some(request) && !self.sending => {
                self.answers.insert(question, answer.0);
            }
            Message::Toggle {
                request,
                question,
                answer,
            } if self.request == Some(request) && !self.sending => {
                let selected = self.choices.entry(question).or_default();
                if selected.contains(&answer.0) {
                    selected.retain(|value| value != &answer.0);
                } else {
                    selected.push(answer.0);
                }
            }
            Message::OpenUrl(id) if self.request == Some(id) => {
                if let Some(Request::Secret(request)) = pending(context.and_then(|ctx| ctx.thread))
                    && request.id == id
                    && let Some(url) = &request.url
                {
                    self.error = open::that_detached(url)
                        .err()
                        .map(|error| error.to_string());
                }
            }
            action @ (Message::Send(id) | Message::Decline(id))
                if self.request == Some(id) && !self.sending =>
            {
                let Some(context) = context else {
                    return Task::none();
                };
                let Some(thread) = context.thread else {
                    return Task::none();
                };
                let Some(request) = pending(Some(thread)).filter(|request| request.id() == id)
                else {
                    return Task::none();
                };
                let thread = thread.id.clone();
                let answers: BTreeMap<_, _> = self
                    .answers
                    .iter()
                    .filter(|(_, answer)| !answer.trim().is_empty())
                    .map(|(id, answer)| (id.clone(), answer.clone()))
                    .collect();
                let decline = matches!(action, Message::Decline(_));
                self.sending = true;
                self.error = None;
                let done = move |result: Result<(), String>| Message::Sent {
                    request: id,
                    error: result.err(),
                };
                match request {
                    Request::Secret(_) => {
                        if let super::Service::Local(service) = context.service {
                            let service = service.clone();
                            return Task::perform(
                                backend::blocking(move || {
                                    let answer = if decline {
                                        SecretAnswer::Decline
                                    } else {
                                        SecretAnswer::Save(answers)
                                    };
                                    service.answer_secret(&thread, id, answer)
                                }),
                                done,
                            );
                        }
                        self.sending = false;
                        return Task::none();
                    }
                    Request::Link(link) => {
                        if let super::Service::Local(service) = context.service {
                            let service = service.clone();
                            let request_id = link.id.clone();
                            let decision = if decline {
                                LinkDecision::Decline
                            } else {
                                LinkDecision::Link {
                                    address: answers.get("address").cloned().unwrap_or_default(),
                                    credential: answers
                                        .get("credential")
                                        .cloned()
                                        .unwrap_or_default(),
                                    access: link.requested_access.clone(),
                                }
                            };
                            return Task::perform(
                                async move {
                                    service
                                        .resolve_link_request(&thread, &request_id, decision)
                                        .await
                                        .map_err(|e| e.to_string())
                                },
                                done,
                            );
                        }
                        self.sending = false;
                        return Task::none();
                    }
                    Request::Handoff(_) => {
                        if let super::Service::Local(service) = context.service {
                            let service = service.clone();
                            let decision = if decline {
                                HandoffDecision::Decline
                            } else {
                                HandoffDecision::Accept {
                                    environment_id: answers.get("environmentId").cloned(),
                                    project_id: answers.get("projectId").cloned(),
                                }
                            };
                            return Task::perform(
                                async move {
                                    service
                                        .resolve_thread_handoff(&thread, decision)
                                        .await
                                        .map_err(|e| e.to_string())
                                },
                                done,
                            );
                        }
                        self.sending = false;
                        return Task::none();
                    }
                    Request::Question(_) => {}
                }
                let Request::Question(pending) = request else {
                    return Task::none();
                };
                if decline {
                    if !pending.message_response {
                        self.sending = false;
                        return Task::none();
                    }
                    return match context.service {
                        super::Service::Local(service) => {
                            let service = service.clone();
                            Task::perform(
                                backend::blocking(move || service.dismiss_question(&thread, id)),
                                done,
                            )
                        }
                        super::Service::Remote(remote) => {
                            let remote = remote.clone();
                            Task::perform(
                                async move {
                                    remote
                                        .call(
                                            "orchestration.dispatchCommand",
                                            json!({
                                                "type": "runtime-request.respond",
                                                "commandId": Uuid::new_v4(),
                                                "threadId": thread,
                                                "requestId": id,
                                                "decision": "cancel",
                                            }),
                                        )
                                        .await
                                        .map_err(|e| e.to_string())
                                },
                                done,
                            )
                        }
                    };
                }
                let answers = pending
                    .questions
                    .iter()
                    .filter_map(|field| {
                        let id = field["id"].as_str()?;
                        let text = answers.get(id);
                        let multiple = field["multiSelect"] == true || field["multiple"] == true;
                        let value = if multiple {
                            let mut values = self.choices.get(id).cloned().unwrap_or_default();
                            if let Some(text) = text
                                && !values.contains(text)
                            {
                                values.push(text.clone());
                            }
                            if values.is_empty() {
                                return None;
                            }
                            json!(values)
                        } else {
                            json!(text?)
                        };
                        Some((id.to_owned(), value))
                    })
                    .collect::<serde_json::Map<_, _>>();
                return match context.service {
                    super::Service::Local(service) => {
                        let service = service.clone();
                        Task::perform(
                            async move {
                                service
                                    .answer_questions(&thread, id, answers)
                                    .await
                                    .map_err(|e| e.to_string())
                            },
                            done,
                        )
                    }
                    super::Service::Remote(remote) => {
                        let remote = remote.clone();
                        Task::perform(
                            async move {
                                remote.call("orchestration.dispatchCommand", json!({
                                "type":"runtime-request.respond","commandId":Uuid::new_v4(),
                                "threadId":thread,"requestId":id,"answers":answers
                            })).await.map_err(|e| e.to_string())
                            },
                            done,
                        )
                    }
                };
            }
            Message::Sent { request, error } if self.request == Some(request) => {
                self.sending = false;
                if error.is_none() {
                    self.answers.clear();
                    self.choices.clear();
                }
                self.error = error;
            }
            _ => {}
        }
        Task::none()
    }

    pub(super) fn view<'a>(
        &'a self,
        thread: Option<&'a Thread>,
        max_height: f32,
        card_id: iced::widget::Id,
        cs: Colors,
    ) -> Option<Element<'a, Message>> {
        let current = pending(thread);
        let open = current.is_some();
        let progress = if open && self.cached.is_none() {
            1.0
        } else {
            self.spring.effective(if open { 1.0 } else { 0.0 })
        };
        if !open && progress <= 0.001 {
            return None;
        }
        let active = current.or_else(|| self.cached.as_ref().map(CachedRequest::as_ref))?;
        let card = match active {
            Request::Secret(request) => self.secret_card(request, max_height, cs),
            Request::Link(request) => self.link_card(request, cs),
            Request::Handoff(handoff) => self.handoff_card(handoff, cs),
            Request::Question(request) => self.question_card(request, max_height, cs),
        };
        Some(
            motion::collapse(progress, open, container(card).id(card_id).width(Fill))
                .fade(true)
                .into(),
        )
    }

    fn question_card<'a>(
        &'a self,
        pending: &'a PendingQuestion,
        max_height: f32,
        cs: Colors,
    ) -> Element<'a, Message> {
        let locale = i18n::current();
        let ct = locale.composer();
        let single_question = pending.questions.len() == 1;
        let card_title = if single_question {
            pending
                .questions
                .first()
                .and_then(|question| question["header"].as_str())
                .filter(|header| !header.trim().is_empty())
                .unwrap_or(ct.question_header_fallback)
        } else {
            ct.question_header_fallback
        };
        let header_row = card_header(lucide::LIST_CHECKS, cs.accent, card_title, locale, cs);
        let section_size = style::scaled(12.5);
        let prompt_size = style::scaled(14.0);
        let label_size = style::scaled(13.5);
        let description_size = style::scaled(12.5);
        let input_size = style::scaled(13.0);

        let mut body = column![].spacing(14).width(Fill);
        let mut valid = true;
        for question in &pending.questions {
            let Some(id) = question["id"].as_str() else {
                continue;
            };
            let value = self.answers.get(id).map_or("", String::as_str);
            let multiple = question["multiSelect"] == true || question["multiple"] == true;
            let selected = self.choices.get(id).map_or(&[][..], Vec::as_slice);
            valid &= question["optional"] == true
                || !value.trim().is_empty()
                || multiple && !selected.is_empty();
            let header = question["header"]
                .as_str()
                .filter(|header| !header.trim().is_empty())
                .unwrap_or(ct.question_header_fallback);
            let prompt_text = question["question"].as_str().unwrap_or_default();
            let mut content = column![].spacing(8).width(Fill);
            if !single_question {
                content = content.push(
                    text(header)
                        .size(section_size)
                        .color(cs.muted)
                        .font(style::font_medium(locale))
                        .width(Fill),
                );
            }
            if !prompt_text.trim().is_empty() {
                content = content.push(
                    text(prompt_text)
                        .size(prompt_size)
                        .font(style::font_medium(locale))
                        .line_height(text::LineHeight::Relative(1.45))
                        .color(cs.text)
                        .width(Fill),
                );
            }
            for option in question["options"].as_array().into_iter().flatten() {
                let Some(label) = option["label"].as_str() else {
                    continue;
                };
                let answer = option["value"].as_str().unwrap_or(label);
                let is_selected =
                    (!multiple && answer == value) || selected.iter().any(|s| s == answer);
                let description = option["description"]
                    .as_str()
                    .filter(|text| !text.is_empty());
                let indicator_icon = match (multiple, is_selected) {
                    (true, true) => lucide::SQUARE_CHECK,
                    (true, false) => lucide::SQUARE,
                    (false, true) => lucide::CIRCLE_CHECK,
                    (false, false) => lucide::CIRCLE,
                };
                let indicator = container(indicator_icon.sized(16).color(if is_selected {
                    cs.accent
                } else {
                    cs.muted
                }))
                .padding(Padding::ZERO.top(2.0));
                let mut text_column = column![
                    text(label)
                        .size(label_size)
                        .font(style::font_medium(locale))
                        .line_height(text::LineHeight::Relative(1.4))
                        .color(cs.text)
                        .width(Fill),
                ]
                .spacing(4)
                .width(Fill);
                if let Some(description) = description {
                    text_column = text_column.push(
                        text(description)
                            .size(description_size)
                            .line_height(text::LineHeight::Relative(1.45))
                            .color(cs.muted)
                            .width(Fill),
                    );
                }
                let option_body = row![indicator, text_column]
                    .spacing(10)
                    .align_y(Alignment::Start)
                    .width(Fill);
                content = content.push(
                    style::control_with(
                        option_body,
                        if is_selected {
                            ButtonStyle::Selected
                        } else {
                            ButtonStyle::Outline
                        },
                    )
                    .height(iced::Length::Shrink)
                    .padding([10, 12])
                    .width(Fill)
                    .align_x(Horizontal::Left)
                    .disabled(self.sending)
                    .on_press_maybe((!self.sending).then(|| {
                        if multiple {
                            Message::Toggle {
                                request: pending.id,
                                question: id.to_owned(),
                                answer: AnswerText(answer.to_owned()),
                            }
                        } else {
                            Message::Edit {
                                request: pending.id,
                                question: id.to_owned(),
                                answer: AnswerText(answer.to_owned()),
                            }
                        }
                    })),
                );
            }
            if question["allowCustomAnswer"] == true
                || question["options"].as_array().is_none_or(Vec::is_empty)
                || question["isSecret"] == true
            {
                let request = pending.id;
                let question_id = id.to_owned();
                let placeholder = if question["options"]
                    .as_array()
                    .is_some_and(|opts| !opts.is_empty())
                {
                    ct.custom_answer_placeholder
                } else {
                    ct.answer_placeholder
                };
                content = content.push(
                    input(placeholder, value)
                        .text_size(input_size)
                        .padding([8, 12])
                        .secure(question["isSecret"] == true)
                        .width(Fill)
                        .on_input_maybe((!self.sending).then_some(move |answer| Message::Edit {
                            request,
                            question: question_id.clone(),
                            answer: AnswerText(answer),
                        })),
                );
            }
            body = body.push(content);
        }
        let scroll_max_height = (max_height - 116.0).clamp(112.0, 320.0);
        let content = column![
            header_row,
            container(scrolling::vertical(
                body.padding(Padding::ZERO.right(4)),
                |scroll| scroll.width(Fill)
            ))
            .max_height(scroll_max_height)
            .width(Fill),
            self.error.as_deref().map(|error| {
                text(error)
                    .size(style::scaled(12.5))
                    .color(cs.danger)
                    .width(Fill)
            }),
            row![
                Space::new().width(Fill),
                pending.message_response.then(|| {
                    action_button(
                        ct.dismiss,
                        ButtonStyle::Plain,
                        (!self.sending).then_some(Message::Decline(pending.id)),
                    )
                }),
                action_button(
                    ct.submit_answers,
                    ButtonStyle::Primary,
                    (valid && !self.sending).then_some(Message::Send(pending.id)),
                ),
            ]
            .spacing(8)
            .align_y(Center),
        ]
        .spacing(12)
        .width(Fill);
        panel_card(content, cs)
    }

    fn secret_card<'a>(
        &'a self,
        request: &'a SecretRequest,
        max_height: f32,
        cs: Colors,
    ) -> Element<'a, Message> {
        let locale = i18n::current();
        let ct = locale.composer();
        let id = request.id;
        let mut valid = true;
        let body_size = style::scaled(13.0);
        let label_size = style::scaled(12.5);
        let mut fields = column![
            text(&request.reason)
                .size(body_size)
                .line_height(text::LineHeight::Relative(1.45))
                .color(cs.muted)
                .width(Fill),
        ]
        .spacing(8)
        .width(Fill);
        if request.url.is_some() {
            fields = fields.push(
                style::control(ct.open_setup_page, ButtonStyle::Outline)
                    .size(Size::Sm)
                    .text_size(style::scaled(12.5))
                    .padding_x(12.0)
                    .on_press(Message::OpenUrl(id)),
            );
        }
        let inputs: Vec<_> = request.fields.as_ref().map_or_else(
            || vec![("", None, request.placeholder.as_deref(), true)],
            |fields| {
                fields
                    .iter()
                    .map(|field| {
                        (
                            field.name.as_str(),
                            Some(field.label.as_str()),
                            field.placeholder.as_deref(),
                            field.secret.unwrap_or(true),
                        )
                    })
                    .collect()
            },
        );
        for (name, label, placeholder, secret) in inputs {
            if let Some(label) = label {
                fields = fields.push(
                    text(label)
                        .size(label_size)
                        .font(style::font_medium(locale))
                        .color(cs.text)
                        .width(Fill),
                );
            }
            let value = self.answers.get(name).map_or("", String::as_str);
            valid &= !value.trim().is_empty();
            let name = name.to_owned();
            let field = input(
                placeholder.unwrap_or(if secret {
                    ct.secret_placeholder
                } else {
                    ct.value_placeholder
                }),
                value,
            )
            .text_size(body_size)
            .padding([8, 12])
            .secure(secret)
            .width(Fill)
            .on_input_maybe((!self.sending).then_some(move |answer| Message::Edit {
                request: id,
                question: name.clone(),
                answer: AnswerText(answer),
            }));
            fields = fields.push(field);
        }
        let scroll_max_height = (max_height - 116.0).clamp(112.0, 280.0);
        let content = column![
            card_header(lucide::KEY_ROUND, cs.warning, &request.label, locale, cs),
            container(scrolling::vertical(
                fields.padding(Padding::ZERO.right(4)),
                |scroll| scroll.width(Fill)
            ))
            .max_height(scroll_max_height)
            .width(Fill),
            self.error.as_deref().map(|error| {
                text(error)
                    .size(style::scaled(12.5))
                    .color(cs.danger)
                    .width(Fill)
            }),
            row![
                Space::new().width(Fill),
                action_button(
                    ct.decline,
                    ButtonStyle::Plain,
                    (!self.sending).then_some(Message::Decline(id)),
                ),
                action_button(
                    ct.save_secret,
                    ButtonStyle::Primary,
                    (valid && !self.sending).then_some(Message::Send(id)),
                ),
            ]
            .spacing(8)
            .align_y(Center),
        ]
        .spacing(12)
        .width(Fill);
        panel_card(content, cs)
    }

    fn link_card<'a>(&'a self, request: &'a LinkRequest, cs: Colors) -> Element<'a, Message> {
        let locale = i18n::current();
        let ct = locale.composer();
        let id = Request::Link(request).id();
        let address = self.answers.get("address").map_or("", String::as_str);
        let credential = self.answers.get("credential").map_or("", String::as_str);
        let has_embedded_token = address.contains("token=");
        let valid =
            !address.trim().is_empty() && (!credential.trim().is_empty() || has_embedded_token);
        let heading = locale.link_environment_heading(request.hint.as_deref());
        let body_size = style::scaled(13.0);
        let mut fields = column![].spacing(8).width(Fill);
        if !request.reason.trim().is_empty() {
            fields = fields.push(
                text(&request.reason)
                    .size(body_size)
                    .line_height(text::LineHeight::Relative(1.45))
                    .color(cs.muted)
                    .width(Fill),
            );
        }
        if let Some(access) = request.requested_access.as_deref() {
            fields = fields.push(
                text(locale.requested_access(access))
                    .size(style::scaled(12.5))
                    .color(cs.muted)
                    .width(Fill),
            );
        }
        fields = fields.push(
            input(ct.link_address_placeholder, address)
                .text_size(body_size)
                .padding([8, 12])
                .width(Fill)
                .on_input_maybe((!self.sending).then_some(move |value| Message::Edit {
                    request: id,
                    question: "address".into(),
                    answer: AnswerText(value),
                })),
        );
        fields = fields.push(
            input(ct.link_credential_placeholder, credential)
                .text_size(body_size)
                .padding([8, 12])
                .secure(true)
                .width(Fill)
                .on_input_maybe((!self.sending).then_some(move |value| Message::Edit {
                    request: id,
                    question: "credential".into(),
                    answer: AnswerText(value),
                })),
        );
        let content = column![
            card_header(lucide::LINK, cs.accent, heading, locale, cs),
            fields,
            self.error.as_deref().map(|error| {
                text(error)
                    .size(style::scaled(12.5))
                    .color(cs.danger)
                    .width(Fill)
            }),
            row![
                Space::new().width(Fill),
                action_button(
                    ct.decline,
                    ButtonStyle::Plain,
                    (!self.sending).then_some(Message::Decline(id)),
                ),
                action_button(
                    ct.link_environment,
                    ButtonStyle::Primary,
                    (valid && !self.sending).then_some(Message::Send(id)),
                ),
            ]
            .spacing(8)
            .align_y(Center),
        ]
        .spacing(12)
        .width(Fill);
        panel_card(content, cs)
    }

    fn handoff_card<'a>(
        &'a self,
        handoff: &'a ThreadHandoffState,
        cs: Colors,
    ) -> Element<'a, Message> {
        let locale = i18n::current();
        let ct = locale.composer();
        let id = Request::Handoff(handoff).id();
        let env_id = self.answers.get("environmentId").map_or("", String::as_str);
        let project_id = self.answers.get("projectId").map_or("", String::as_str);
        let heading = locale.move_thread_heading(handoff.label.as_deref());
        let body_size = style::scaled(13.0);
        let mut fields = column![
            text(ct.handoff_description)
                .size(body_size)
                .line_height(text::LineHeight::Relative(1.45))
                .color(cs.muted)
                .width(Fill),
        ]
        .spacing(8)
        .width(Fill);
        if handoff.environment_id.is_none() {
            fields = fields.push(
                input(ct.handoff_env_placeholder, env_id)
                    .text_size(body_size)
                    .padding([8, 12])
                    .width(Fill)
                    .on_input_maybe((!self.sending).then_some(move |value| Message::Edit {
                        request: id,
                        question: "environmentId".into(),
                        answer: AnswerText(value),
                    })),
            );
        }
        if handoff.project_id.is_none() {
            fields = fields.push(
                input(ct.handoff_project_placeholder, project_id)
                    .text_size(body_size)
                    .padding([8, 12])
                    .width(Fill)
                    .on_input_maybe((!self.sending).then_some(move |value| Message::Edit {
                        request: id,
                        question: "projectId".into(),
                        answer: AnswerText(value),
                    })),
            );
        }
        let error_text = self.error.as_deref().or(handoff.failure.as_deref());
        let content = column![
            card_header(lucide::ARROW_RIGHT_LEFT, cs.accent, heading, locale, cs),
            fields,
            error_text.map(|error| {
                text(error)
                    .size(style::scaled(12.5))
                    .color(cs.danger)
                    .width(Fill)
            }),
            row![
                Space::new().width(Fill),
                action_button(
                    ct.decline,
                    ButtonStyle::Plain,
                    (!self.sending).then_some(Message::Decline(id)),
                ),
                action_button(
                    ct.move_thread,
                    ButtonStyle::Primary,
                    (!self.sending).then_some(Message::Send(id)),
                ),
            ]
            .spacing(8)
            .align_y(Center),
        ]
        .spacing(12)
        .width(Fill);
        panel_card(content, cs)
    }
}

fn card_header<'a>(
    icon: shadcn_iced::Icon,
    icon_color: iced::Color,
    title: impl text::IntoFragment<'a>,
    locale: i18n::Locale,
    cs: Colors,
) -> Element<'a, Message> {
    row![
        icon.sized(16).color(icon_color),
        text(title)
            .size(style::scaled(14.5))
            .font(style::font_heading(locale))
            .color(cs.text)
            .width(Fill),
    ]
    .spacing(8)
    .align_y(Center)
    .width(Fill)
    .into()
}

fn action_button<'a>(
    label: impl Into<String>,
    variant: ButtonStyle,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    style::control(label, variant)
        .size(Size::Default)
        .text_size(style::scaled(13.0))
        .padding_x(14.0)
        .disabled(on_press.is_none())
        .on_press_maybe(on_press)
        .into()
}

fn panel_card<'a>(content: impl Into<Element<'a, Message>>, cs: Colors) -> Element<'a, Message> {
    style::elevated_surface_alpha(
        content,
        cs.elevated,
        cs.border,
        Radius::XL,
        ShadowLevel::Floating,
        cs.dark,
        cs.opacity,
    )
    .padding([14, 16])
    .width(Fill)
    .into()
}

fn pending(thread: Option<&Thread>) -> Option<Request<'_>> {
    let thread = thread?;
    if let Some(run) = thread.runs.last().filter(|run| run.status.is_active()) {
        if let Some(secret) = run
            .secret_requests
            .iter()
            .find(|request| request.status == SecretStatus::Pending)
        {
            return Some(Request::Secret(secret));
        }
        if let Some(question) = run.questions.first() {
            return Some(Request::Question(question));
        }
        if let Some(link) = run
            .link_requests
            .iter()
            .find(|request| request.status == LinkRequestStatus::Pending)
        {
            return Some(Request::Link(link));
        }
    }
    for run in thread.runs.iter().rev() {
        if let Some(link) = run
            .link_requests
            .iter()
            .find(|request| request.status == LinkRequestStatus::Pending)
        {
            return Some(Request::Link(link));
        }
        if run.status == RunStatus::Completed
            && let Some(question) = run
                .questions
                .iter()
                .find(|question| question.message_response)
        {
            return Some(Request::Question(question));
        }
    }
    thread
        .metadata
        .handoff
        .as_ref()
        .filter(|handoff| handoff.state == "proposed")
        .map(Request::Handoff)
}
