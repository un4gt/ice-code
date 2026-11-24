use std::collections::HashMap;

use iced::{
    Center, Element, Fill, Task, border,
    keyboard::{Key, key::Named},
    widget::{Space, column, pick_list, row, text, text_editor},
};
use t3coder_core::orchestration::{ProviderModel, Thread};
use t3coder_server::local::{ProviderCatalog, Session};

use crate::app::{
    backend,
    style::{self, ButtonStyle, Colors, Icon},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct Model {
    slug: String,
    name: String,
}

impl std::fmt::Display for Model {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.name)
    }
}

impl From<&ProviderModel> for Model {
    fn from(model: &ProviderModel) -> Self {
        Self {
            slug: model.slug.clone(),
            name: model.name.clone(),
        }
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(in crate::app) struct Target {
    project: String,
    thread: Option<String>,
}

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Edit(text_editor::Action),
    Select(Model),
    Send,
    Stop,
    Sent {
        target: Target,
        prompt: String,
        result: Result<String, String>,
    },
    Stopped {
        target: Target,
        result: Result<(), String>,
    },
}

pub(super) enum Action {
    None,
    Task(Task<Message>),
    Sent(String),
}

pub(super) struct Context<'a> {
    pub(super) session: &'a Session,
    pub(super) catalog: Option<&'a ProviderCatalog>,
    pub(super) thread: Option<&'a Thread>,
}

#[derive(Default)]
struct Draft {
    text: text_editor::Content,
    model: Option<Model>,
    sending: bool,
    stopping: bool,
    error: Option<String>,
}

#[derive(Default)]
pub(super) struct Composer {
    active: Option<Target>,
    drafts: HashMap<Target, Draft>,
    empty: Draft,
}

impl Composer {
    pub(super) fn select(&mut self, project: Option<&str>, thread: Option<&str>) {
        if self
            .active
            .as_ref()
            .map(|target| (target.project.as_str(), target.thread.as_deref()))
            != project.map(|project| (project, thread))
        {
            self.active = project.map(|project| Target {
                project: project.to_owned(),
                thread: thread.map(str::to_owned),
            });
        }
    }

    fn current(&self) -> &Draft {
        self.active
            .as_ref()
            .and_then(|target| self.drafts.get(target))
            .unwrap_or(&self.empty)
    }

    fn edit(&mut self) -> Option<&mut Draft> {
        Some(self.drafts.entry(self.active.clone()?).or_default())
    }

    pub(super) fn update(&mut self, message: Message, context: Option<Context<'_>>) -> Action {
        match message {
            Message::Edit(action) => {
                if let Some(draft) = self.edit() {
                    draft.text.perform(action);
                }
            }
            Message::Select(model) => {
                if let Some(draft) = self.edit() {
                    draft.model = Some(model);
                }
            }
            Message::Send => return context.map_or(Action::None, |context| self.send(context)),
            Message::Stop => return context.map_or(Action::None, |context| self.stop(context)),
            Message::Sent {
                target,
                prompt,
                result,
            } => return self.sent(target, &prompt, result),
            Message::Stopped {
                target,
                result: Err(error),
            } => {
                if let Some(draft) = self.drafts.get_mut(&target) {
                    draft.stopping = false;
                    draft.error = Some(error);
                }
            }
            Message::Stopped { .. } => {}
        }
        Action::None
    }

    fn sent(&mut self, target: Target, prompt: &str, result: Result<String, String>) -> Action {
        let Some(draft) = self.drafts.get_mut(&target) else {
            return Action::None;
        };
        draft.sending = false;
        let thread = match result {
            Ok(thread) => thread,
            Err(error) => {
                draft.error = Some(error);
                return Action::None;
            }
        };
        if draft.text.text().trim() == prompt {
            draft.text = text_editor::Content::new();
        }
        let active = self.active.as_ref() == Some(&target);
        if target.thread.is_none() {
            let new_target = Target {
                project: target.project.clone(),
                thread: Some(thread.clone()),
            };
            if let Some(draft) = self.drafts.remove(&target) {
                self.drafts.entry(new_target.clone()).or_insert(draft);
            }
            if active {
                self.active = Some(new_target);
            }
        }
        if active {
            Action::Sent(thread)
        } else {
            Action::None
        }
    }

    fn send(&mut self, context: Context<'_>) -> Action {
        let Some(target) = self.active.clone() else {
            return Action::None;
        };
        let Some(draft) = self.drafts.get_mut(&target) else {
            return Action::None;
        };
        let prompt = draft.text.text().trim().to_owned();
        if draft.sending || prompt.is_empty() || is_running(context.thread) {
            return Action::None;
        }
        let Some(model) = selection(draft, context.catalog, context.thread) else {
            return Action::None;
        };
        draft.sending = true;
        draft.error = None;
        let session = context.session.clone();
        let request = (
            target.project.clone(),
            target.thread.clone(),
            prompt.clone(),
        );
        Action::Task(Task::perform(
            backend::blocking(move || session.send(request.0, request.1, model.slug, request.2)),
            move |result| Message::Sent {
                target,
                prompt,
                result,
            },
        ))
    }

    fn stop(&mut self, context: Context<'_>) -> Action {
        let Some(target) = self.active.clone() else {
            return Action::None;
        };
        let Some((thread, run)) = context
            .thread
            .and_then(|thread| Some((thread, thread.runs.last()?)))
            .filter(|(_, run)| run.status.is_active())
        else {
            return Action::None;
        };
        let draft = self.drafts.entry(target.clone()).or_default();
        if draft.stopping {
            return Action::None;
        }
        draft.stopping = true;
        let (thread, run) = (thread.id.clone(), run.id);
        let session = context.session.clone();
        Action::Task(Task::perform(
            backend::blocking(move || session.interrupt(&thread, run)),
            move |result| Message::Stopped { target, result },
        ))
    }

    pub(super) fn sync(&mut self, thread: Option<&Thread>) {
        if let Some(draft) = self
            .active
            .as_ref()
            .and_then(|target| self.drafts.get_mut(target))
            && !is_running(thread)
        {
            draft.stopping = false;
        }
    }

    pub(super) fn view<'a>(
        &'a self,
        catalog: Option<&'a ProviderCatalog>,
        thread: Option<&'a Thread>,
        send_with_enter: bool,
        cs: Colors,
    ) -> Element<'a, Message> {
        let draft = self.current();
        let active = is_running(thread);
        let chosen = selection(draft, catalog, thread);
        let models: Vec<Model> = catalog
            .into_iter()
            .flat_map(|catalog| &catalog.models)
            .map(Into::into)
            .collect();
        let enabled = chosen.is_some() && !draft.text.text().trim().is_empty() && !draft.sending;
        let control = if active {
            style::icon_button(
                Icon::Stop,
                if draft.stopping { "Stopping" } else { "Stop" },
                cs,
                ButtonStyle::Primary,
                (!draft.stopping).then_some(Message::Stop),
            )
        } else {
            let label = if draft.sending {
                "Sending"
            } else if send_with_enter {
                "Send (Enter)"
            } else {
                "Send (Ctrl+Enter)"
            };
            style::icon_button(
                Icon::Send,
                label,
                cs,
                ButtonStyle::Primary,
                enabled.then_some(Message::Send),
            )
        };
        let actions = row![
            Space::new().width(Fill),
            Icon::Agent.view(cs.muted, 15),
            pick_list(models, chosen, Message::Select)
                .placeholder("Codex model")
                .text_size(13)
                .padding([5, 7])
                .style(move |_, _| pick_list::Style {
                    background: cs.composer.into(),
                    text_color: cs.text,
                    placeholder_color: cs.muted,
                    handle_color: cs.muted,
                    border: border::rounded(6),
                }),
            control,
        ]
        .align_y(Center)
        .spacing(5);
        let editor = text_editor(&draft.text)
            .placeholder("Ask Codex about this workspace…")
            .height((draft.text.line_count() as f32 * 20.0 + 24.0).clamp(64.0, 210.0))
            .size(15)
            .padding([9, 6])
            .on_action(Message::Edit)
            .style(move |_, _| text_editor::Style {
                background: cs.composer.into(),
                border: border::rounded(0),
                placeholder: cs.muted,
                value: cs.text,
                selection: cs.selected,
            })
            .key_binding(move |key| {
                if matches!(key.status, text_editor::Status::Focused { .. })
                    && key.key == Key::Named(Named::Enter)
                    && !key.modifiers.shift()
                    && !key.modifiers.alt()
                    && (key.modifiers.command() || send_with_enter)
                {
                    return Some(text_editor::Binding::Custom(Message::Send));
                }
                text_editor::Binding::from_key_press(key)
            });
        let mut body = column![editor, actions].spacing(3);
        let error = draft
            .error
            .as_deref()
            .or_else(|| catalog.and_then(|catalog| catalog.error.as_deref()));
        if let Some(error) = error {
            body = body.push(text(error).size(12).color(cs.danger));
        }
        style::surface(body.padding([7, 10]), cs.composer, Some(cs.line), 17.0)
            .width(Fill)
            .into()
    }
}

fn selection(
    draft: &Draft,
    catalog: Option<&ProviderCatalog>,
    thread: Option<&Thread>,
) -> Option<Model> {
    let catalog = catalog.filter(|catalog| catalog.available)?;
    let selected = draft
        .model
        .as_ref()
        .map(|model| model.slug.as_str())
        .or_else(|| thread.map(|thread| thread.model.model.as_str()));
    selected
        .and_then(|slug| catalog.models.iter().find(|model| model.slug == slug))
        .or_else(|| catalog.models.iter().find(|model| model.is_default))
        .or(catalog.models.first())
        .map(Into::into)
}

fn is_running(thread: Option<&Thread>) -> bool {
    thread
        .and_then(|thread| thread.runs.last())
        .is_some_and(|run| run.status.is_active())
}
