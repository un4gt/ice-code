use std::{collections::BTreeMap, fmt};

use ice::client::{HandoffDecision, LinkDecision, SecretAnswer};
use ice::orchestration::{LinkRequest, PendingQuestion, SecretRequest, Thread, ThreadHandoffState};
use ice_desktop_client::requests::{InputRequest as Request, pending_input};
use ice_ui::Element;
use iced::{
    Alignment, Center, Fill, Task,
    alignment::Horizontal,
    widget::{column, container, row},
};
use serde_json::json;
use shadcn_iced::icon::lucide;
use uuid::Uuid;

use super::{Context, prompt::Prompt};
use crate::{
    i18n, motion,
    style::{self, ButtonStyle},
};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug)]
pub enum Message {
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
pub enum AnswerText {
    Input(String),
    Choice(String),
}

impl AnswerText {
    fn value(&self) -> &str {
        match self {
            Self::Input(text) | Self::Choice(text) => text,
        }
    }

    fn input(&self) -> &str {
        match self {
            Self::Input(text) => text,
            Self::Choice(_) => "",
        }
    }
}

impl fmt::Debug for AnswerText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[private]")
    }
}

enum CachedRequest {
    Secret(SecretRequest),
    Question(PendingQuestion),
    Link(LinkRequest),
    Handoff(ThreadHandoffState),
}

impl CachedRequest {
    fn snapshot(request: &Request<'_>) -> Self {
        match request {
            Request::Secret(request) => Self::Secret((*request).clone()),
            Request::Question(request) => Self::Question((*request).clone()),
            Request::Link(request) => Self::Link((*request).clone()),
            Request::Handoff(handoff) => Self::Handoff((*handoff).clone()),
        }
    }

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
    answers: BTreeMap<String, AnswerText>,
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
        if let Some(next) = thread.and_then(pending_input) {
            let id = next.id();
            let opening = self.request.is_none() || self.spring.target() < 0.5;
            if self.request != Some(id) {
                self.request = Some(id);
                self.answers.clear();
                match next {
                    Request::Link(link) => {
                        if let Some(url) = &link.url {
                            self.answers
                                .insert("address".into(), AnswerText::Input(url.clone()));
                        }
                    }
                    Request::Handoff(handoff) => {
                        if let Some(env_id) = &handoff.environment_id {
                            self.answers
                                .insert("environmentId".into(), AnswerText::Input(env_id.clone()));
                        }
                        if let Some(project_id) = &handoff.project_id {
                            self.answers
                                .insert("projectId".into(), AnswerText::Input(project_id.clone()));
                        }
                    }
                    _ => {}
                }
                self.choices.clear();
                self.sending = false;
                self.error = None;
            }
            if self.cached.as_ref().is_none_or(|cached| cached.id() != id) {
                self.cached = Some(CachedRequest::snapshot(&next));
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
                self.answers.insert(question, answer);
            }
            Message::Toggle {
                request,
                question,
                answer: AnswerText::Choice(answer),
            } if self.request == Some(request) && !self.sending => {
                let selected = self.choices.entry(question).or_default();
                if selected.contains(&answer) {
                    selected.retain(|value| value != &answer);
                } else {
                    selected.push(answer);
                }
            }
            Message::OpenUrl(id) if self.request == Some(id) => {
                if let Some(Request::Secret(request)) =
                    context.and_then(|ctx| ctx.thread).and_then(pending_input)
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
                let Some(request) = pending_input(thread).filter(|request| request.id() == id)
                else {
                    return Task::none();
                };
                let thread = thread.id.clone();
                let answers: BTreeMap<_, _> = self
                    .answers
                    .iter()
                    .filter(|(_, answer)| !answer.value().trim().is_empty())
                    .map(|(id, answer)| (id.clone(), answer.value().to_owned()))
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
                            let service = service.to_owned_service();
                            return Task::perform(
                                ice_desktop_platform::blocking(move || {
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
                            let service = service.to_owned_service();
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
                            let service = service.to_owned_service();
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
                            let service = service.to_owned_service();
                            Task::perform(
                                ice_desktop_platform::blocking(move || {
                                    service.dismiss_question(&thread, id)
                                }),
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
                        let service = service.to_owned_service();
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
        layout: Prompt,
        card_id: iced::widget::Id,
    ) -> Option<Element<'a, Message>> {
        let current = thread.and_then(pending_input);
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
            Request::Secret(request) => self.secret_card(request, layout),
            Request::Link(request) => self.link_card(request, layout),
            Request::Handoff(handoff) => self.handoff_card(handoff, layout),
            Request::Question(request) => self.question_card(request, layout),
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
        layout: Prompt,
    ) -> Element<'a, Message> {
        let cs = layout.colors;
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
        let mut body = column![].spacing(12).width(Fill);
        let mut valid = true;
        for question in &pending.questions {
            let Some(id) = question["id"].as_str() else {
                continue;
            };
            let response = self.answers.get(id);
            let multiple = question["multiSelect"] == true || question["multiple"] == true;
            let selected = self.choices.get(id).map_or(&[][..], Vec::as_slice);
            valid &= question["optional"] == true
                || response.is_some_and(|answer| !answer.value().trim().is_empty())
                || multiple && !selected.is_empty();
            let header = question["header"]
                .as_str()
                .filter(|header| !header.trim().is_empty())
                .unwrap_or(ct.question_header_fallback);
            let prompt_text = question["question"].as_str().unwrap_or_default();
            let mut content = column![].spacing(8).width(Fill);
            if !single_question {
                content = content.push(
                    layout
                        .label(header)
                        .color(cs.muted)
                        .font(style::font_medium(locale)),
                );
            }
            if !prompt_text.trim().is_empty() {
                content = content.push(layout.label(prompt_text));
            }
            for option in question["options"].as_array().into_iter().flatten() {
                let Some(label) = option["label"].as_str() else {
                    continue;
                };
                let answer = option["value"].as_str().unwrap_or(label);
                let is_selected = if multiple {
                    selected.iter().any(|s| s == answer)
                } else {
                    matches!(response, Some(AnswerText::Choice(value)) if value == answer)
                };
                let description = option["description"]
                    .as_str()
                    .filter(|text| !text.is_empty());
                let indicator_icon = match (multiple, is_selected) {
                    (true, true) => lucide::SQUARE_CHECK,
                    (true, false) => lucide::SQUARE,
                    (false, true) => lucide::CIRCLE_CHECK,
                    (false, false) => lucide::CIRCLE,
                };
                let indicator = container(
                    indicator_icon
                        .sized(layout.icon_size())
                        .color(if is_selected { cs.accent } else { cs.muted }),
                )
                .height(layout.line_height)
                .align_y(Center);
                let text_column = column![
                    layout.label(label),
                    description.map(|description| layout.label(description).color(cs.muted)),
                ]
                .spacing(2)
                .width(Fill);
                let option_body = row![indicator, text_column]
                    .spacing(8)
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
                    .padding(layout.option_padding())
                    .width(Fill)
                    .align_x(Horizontal::Left)
                    .disabled(self.sending)
                    .on_press_maybe((!self.sending).then(|| {
                        if multiple {
                            Message::Toggle {
                                request: pending.id,
                                question: id.to_owned(),
                                answer: AnswerText::Choice(answer.to_owned()),
                            }
                        } else {
                            Message::Edit {
                                request: pending.id,
                                question: id.to_owned(),
                                answer: AnswerText::Choice(answer.to_owned()),
                            }
                        }
                    })),
                );
            }
            if question["allowCustomAnswer"] == true
                || question["options"].as_array().is_none_or(Vec::is_empty)
                || question["isSecret"] == true
            {
                let placeholder = if question["options"]
                    .as_array()
                    .is_some_and(|opts| !opts.is_empty())
                {
                    ct.custom_answer_placeholder
                } else {
                    ct.answer_placeholder
                };
                content = content.push(self.answer_field(
                    layout,
                    pending.id,
                    id,
                    placeholder,
                    question["isSecret"] == true,
                ));
            }
            body = body.push(content);
        }
        let dismiss = pending.message_response.then_some((
            ct.dismiss,
            (!self.sending).then_some(Message::Decline(pending.id)),
        ));
        layout.card(
            (lucide::LIST_CHECKS, cs.accent),
            card_title,
            body,
            self.error.as_deref(),
            dismiss,
            (
                ct.submit_answers,
                (valid && !self.sending).then_some(Message::Send(pending.id)),
            ),
        )
    }

    fn answer_field<'a>(
        &self,
        layout: Prompt,
        request: Uuid,
        name: &str,
        placeholder: &str,
        secure: bool,
    ) -> Element<'a, Message> {
        let value = self.answers.get(name).map_or("", AnswerText::input);
        let question = name.to_owned();
        layout.field(
            placeholder,
            value,
            secure,
            (!self.sending).then_some(move |answer| Message::Edit {
                request,
                question: question.clone(),
                answer: AnswerText::Input(answer),
            }),
        )
    }

    fn secret_card<'a>(
        &'a self,
        request: &'a SecretRequest,
        layout: Prompt,
    ) -> Element<'a, Message> {
        let cs = layout.colors;
        let locale = i18n::current();
        let ct = locale.composer();
        let id = request.id;
        let mut valid = true;
        let mut fields = column![layout.label(&request.reason).color(cs.muted)].spacing(8);
        if request.url.is_some() {
            fields = fields.push(layout.action(
                ct.open_setup_page,
                ButtonStyle::Outline,
                Some(Message::OpenUrl(id)),
            ));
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
                fields = fields.push(layout.label(label).font(style::font_medium(locale)));
            }
            valid &= self
                .answers
                .get(name)
                .is_some_and(|value| !value.input().trim().is_empty());
            let placeholder = placeholder.unwrap_or(if secret {
                ct.secret_placeholder
            } else {
                ct.value_placeholder
            });
            fields = fields.push(self.answer_field(layout, id, name, placeholder, secret));
        }
        layout.card(
            (lucide::KEY_ROUND, cs.warning),
            &request.label,
            fields,
            self.error.as_deref(),
            Some((ct.decline, (!self.sending).then_some(Message::Decline(id)))),
            (
                ct.save_secret,
                (valid && !self.sending).then_some(Message::Send(id)),
            ),
        )
    }

    fn link_card<'a>(&'a self, request: &'a LinkRequest, layout: Prompt) -> Element<'a, Message> {
        let cs = layout.colors;
        let locale = i18n::current();
        let ct = locale.composer();
        let id = Request::Link(request).id();
        let address = self.answers.get("address").map_or("", AnswerText::input);
        let credential = self.answers.get("credential").map_or("", AnswerText::input);
        let has_embedded_token = address.contains("token=");
        let valid =
            !address.trim().is_empty() && (!credential.trim().is_empty() || has_embedded_token);
        let heading = locale.link_environment_heading(request.hint.as_deref());
        let mut fields = column![].spacing(8);
        if !request.reason.trim().is_empty() {
            fields = fields.push(layout.label(&request.reason).color(cs.muted));
        }
        if let Some(access) = request.requested_access.as_deref() {
            fields = fields.push(
                layout
                    .label(locale.requested_access(access))
                    .color(cs.muted),
            );
        }
        fields = fields.push(self.answer_field(
            layout,
            id,
            "address",
            ct.link_address_placeholder,
            false,
        ));
        fields = fields.push(self.answer_field(
            layout,
            id,
            "credential",
            ct.link_credential_placeholder,
            true,
        ));
        layout.card(
            (lucide::LINK, cs.accent),
            heading,
            fields,
            self.error.as_deref(),
            Some((ct.decline, (!self.sending).then_some(Message::Decline(id)))),
            (
                ct.link_environment,
                (valid && !self.sending).then_some(Message::Send(id)),
            ),
        )
    }

    fn handoff_card<'a>(
        &'a self,
        handoff: &'a ThreadHandoffState,
        layout: Prompt,
    ) -> Element<'a, Message> {
        let cs = layout.colors;
        let locale = i18n::current();
        let ct = locale.composer();
        let id = Request::Handoff(handoff).id();
        let mut fields = column![layout.label(ct.handoff_description).color(cs.muted)].spacing(8);
        if handoff.environment_id.is_none() {
            fields = fields.push(self.answer_field(
                layout,
                id,
                "environmentId",
                ct.handoff_env_placeholder,
                false,
            ));
        }
        if handoff.project_id.is_none() {
            fields = fields.push(self.answer_field(
                layout,
                id,
                "projectId",
                ct.handoff_project_placeholder,
                false,
            ));
        }
        layout.card(
            (lucide::ARROW_RIGHT_LEFT, cs.accent),
            locale.move_thread_heading(handoff.label.as_deref()),
            fields,
            self.error.as_deref().or(handoff.failure.as_deref()),
            Some((ct.decline, (!self.sending).then_some(Message::Decline(id)))),
            (ct.move_thread, (!self.sending).then_some(Message::Send(id))),
        )
    }
}
