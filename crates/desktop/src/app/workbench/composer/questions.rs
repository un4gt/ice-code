use std::{collections::BTreeMap, fmt};

use ice_code_server::local::SecretAnswer;
use iced::{
    Element, Fill, Task,
    widget::{Space, column, container, row, text, text_input},
};
use serde_json::json;
use shadcn_iced::button::Size;
use t3coder_core::orchestration::{PendingQuestion, SecretRequest, SecretStatus, Thread};
use uuid::Uuid;

use super::Context;
use crate::app::{
    backend,
    i18n::Locale,
    scrolling,
    style::{self, ButtonStyle, Colors},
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
}

impl Request<'_> {
    fn id(&self) -> Uuid {
        match self {
            Self::Secret(request) => request.id,
            Self::Question(request) => request.id,
        }
    }
}

#[derive(Default)]
pub(super) struct Panel {
    request: Option<Uuid>,
    answers: BTreeMap<String, String>,
    choices: BTreeMap<String, Vec<String>>,
    sending: bool,
    error: Option<String>,
}

impl Panel {
    pub(super) fn sync(&mut self, thread: Option<&Thread>) {
        let request = pending(thread).map(|request| request.id());
        if self.request != request {
            *self = Self {
                request,
                ..Self::default()
            };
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
                let secret = matches!(request, Request::Secret(_));
                let decline = matches!(action, Message::Decline(_));
                self.sending = true;
                self.error = None;
                let done = move |result: Result<(), String>| Message::Sent {
                    request: id,
                    error: result.err(),
                };
                if secret {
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
                let Request::Question(pending) = request else {
                    return Task::none();
                };
                let answers = pending
                    .questions
                    .iter()
                    .filter_map(|field| {
                        let id = field["id"].as_str()?;
                        let text = answers.get(id);
                        let value = if field["multiSelect"] == true {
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
                            backend::blocking(move || {
                                service.answer_questions(&thread, id, answers)
                            }),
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
        locale: Locale,
        cs: Colors,
    ) -> Option<Element<'a, Message>> {
        let ct = locale.composer();
        let pending = match pending(thread)? {
            Request::Secret(request) => return Some(self.secret_card(request, locale, cs)),
            Request::Question(request) => request,
        };
        let mut body = column![].spacing(8);
        let mut valid = true;
        for question in &pending.questions {
            let Some(id) = question["id"].as_str() else {
                continue;
            };
            let value = self.answers.get(id).map_or("", String::as_str);
            let multiple = question["multiSelect"] == true;
            let selected = self.choices.get(id).map_or(&[][..], Vec::as_slice);
            valid &= question["optional"] == true
                || !value.trim().is_empty()
                || multiple && !selected.is_empty();
            let mut content = column![
                text(
                    question["header"]
                        .as_str()
                        .unwrap_or(ct.question_header_fallback)
                )
                .size(13),
                text(question["question"].as_str().unwrap_or_default()).size(13)
            ]
            .spacing(4);
            for option in question["options"].as_array().into_iter().flatten() {
                let Some(label) = option["label"].as_str() else {
                    continue;
                };
                let answer = option["value"].as_str().unwrap_or(label);
                content = content.push(
                    style::control(
                        label,
                        if (!multiple && answer == value) || selected.iter().any(|s| s == answer) {
                            ButtonStyle::Selected
                        } else {
                            ButtonStyle::Plain
                        },
                    )
                    .size(Size::Sm)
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
                if let Some(description) = option["description"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                {
                    content = content.push(text(description).size(11).color(cs.muted));
                }
            }
            if question["allowCustomAnswer"] == true
                || question["options"].as_array().is_none_or(Vec::is_empty)
                || question["isSecret"] == true
            {
                let request = pending.id;
                let question_id = id.to_owned();
                content = content.push(
                    text_input(ct.answer_placeholder, value)
                        .secure(question["isSecret"] == true)
                        .on_input(move |answer| Message::Edit {
                            request,
                            question: question_id.clone(),
                            answer: AnswerText(answer),
                        }),
                );
            }
            body = body.push(content);
        }
        let content = column![
            container(scrolling::vertical(body, |scroll| scroll.width(Fill))).max_height(250),
            self.error
                .as_deref()
                .map(|error| text(error).size(12).color(cs.danger)),
            row![
                Space::new().width(Fill),
                style::control(ct.submit_answers, ButtonStyle::Primary)
                    .size(Size::Sm)
                    .on_press_maybe((valid && !self.sending).then_some(Message::Send(pending.id)))
            ],
        ]
        .spacing(6);
        Some(
            style::surface(content, cs.sidebar, 9.0)
                .padding(9)
                .width(Fill)
                .into(),
        )
    }

    fn secret_card<'a>(
        &'a self,
        request: &'a SecretRequest,
        locale: Locale,
        cs: Colors,
    ) -> Element<'a, Message> {
        let ct = locale.composer();
        let id = request.id;
        let mut valid = true;
        let mut fields = column![
            text(&request.label).size(13),
            text(&request.reason).size(13).color(cs.muted),
        ]
        .spacing(6);
        if request.url.is_some() {
            fields = fields.push(
                style::control(ct.open_setup_page, ButtonStyle::Plain)
                    .size(Size::Sm)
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
                fields = fields.push(text(label).size(12));
            }
            let value = self.answers.get(name).map_or("", String::as_str);
            valid &= !value.trim().is_empty();
            let name = name.to_owned();
            let input = text_input(
                placeholder.unwrap_or(if secret {
                    ct.secret_placeholder
                } else {
                    ct.value_placeholder
                }),
                value,
            )
            .secure(secret);
            fields = fields.push(if self.sending {
                input
            } else {
                input.on_input(move |answer| Message::Edit {
                    request: id,
                    question: name.clone(),
                    answer: AnswerText(answer),
                })
            });
        }
        let content = column![
            container(scrolling::vertical(fields, |scroll| scroll.width(Fill))).max_height(250),
            self.error
                .as_deref()
                .map(|error| text(error).size(12).color(cs.danger)),
            row![
                Space::new().width(Fill),
                style::control(ct.decline, ButtonStyle::Plain)
                    .size(Size::Sm)
                    .on_press_maybe((!self.sending).then_some(Message::Decline(id))),
                style::control(ct.save_secret, ButtonStyle::Primary)
                    .size(Size::Sm)
                    .on_press_maybe((valid && !self.sending).then_some(Message::Send(id))),
            ]
            .spacing(5)
        ]
        .spacing(6);
        style::surface(content, cs.sidebar, 9.0)
            .padding(9)
            .width(Fill)
            .into()
    }
}

fn pending(thread: Option<&Thread>) -> Option<Request<'_>> {
    let run = thread?.runs.last().filter(|run| run.status.is_active())?;
    run.secret_requests
        .iter()
        .find(|request| request.status == SecretStatus::Pending)
        .map(Request::Secret)
        .or_else(|| run.questions.first().map(Request::Question))
}
