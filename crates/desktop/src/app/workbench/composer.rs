use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use iced::{Task, widget::text_editor};
use t3coder_core::orchestration::{ModelSelection, Thread};
use t3coder_server::local::{MAX_ATTACHMENTS, MessageTarget, ProviderCatalogs, Session};
use uuid::Uuid;

use crate::app::{backend, windows::Shortcut};

mod approval;
mod model_picker;
pub(super) use model_picker::Defaults;
mod questions;
mod view;

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(in crate::app) struct Target {
    project: String,
    thread: Option<String>,
}

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Edit(text_editor::Action),
    ModelPicker(model_picker::Message),
    Approval(approval::Message),
    Question(questions::Message),
    Attach,
    Picked {
        target: Target,
        files: Result<Vec<PathBuf>, String>,
    },
    RemoveAttachment(usize),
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
    ToggleFavorite(ModelSelection),
}

pub(super) struct Context<'a> {
    pub(super) session: &'a Session,
    pub(super) catalog: Option<&'a ProviderCatalogs>,
    pub(super) thread: Option<&'a Thread>,
    pub(super) favorites: &'a [ModelSelection],
    pub(super) title_model: Option<&'a str>,
    pub(super) directory: Option<&'a Path>,
    pub(super) defaults: Defaults<'a>,
}

impl<'a> Context<'a> {
    fn picker(&self) -> Option<model_picker::Context<'a>> {
        model_picker::Context::available(self.catalog, self.thread, self.favorites, self.defaults)
    }
}

#[derive(Default)]
struct Draft {
    id: Option<String>,
    listed: bool,
    text: text_editor::Content,
    files: Vec<PathBuf>,
    choosing: bool,
    selection: model_picker::Selection,
    sending: bool,
    stopping: bool,
    error: Option<String>,
}

pub(super) struct DraftRow<'a> {
    pub(super) id: &'a str,
    pub(super) project: &'a str,
    pub(super) preview: String,
    pub(super) active: bool,
    pub(super) can_discard: bool,
}

#[derive(Default)]
pub(super) struct Composer {
    active: Option<Target>,
    drafts: HashMap<Target, Draft>,
    empty: Draft,
    model_picker: model_picker::ModelPicker,
    approvals: approval::Panel,
    questions: questions::Panel,
}

impl Composer {
    pub(super) fn focus(&self) -> Task<Message> {
        iced::widget::operation::focus(view::EDITOR)
    }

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
            if let Some(target) = &self.active
                && target.thread.is_none()
            {
                let draft = self.drafts.entry(target.clone()).or_default();
                draft.id.get_or_insert_with(|| Uuid::new_v4().to_string());
                draft.listed = true;
            }
            self.model_picker.close();
            self.approvals = approval::Panel::default();
            self.questions = questions::Panel::default();
        }
    }

    pub(super) fn show_draft(&mut self) {
        if let Some(target) = self
            .active
            .as_ref()
            .filter(|target| target.thread.is_none())
            && let Some(draft) = self.drafts.get_mut(target)
        {
            draft.listed = true;
        }
    }

    pub(super) fn draft_rows(&self) -> Vec<DraftRow<'_>> {
        self.drafts
            .iter()
            .filter_map(|(target, draft)| {
                if target.thread.is_some() {
                    return None;
                }
                let preview = draft.text.lines().find(|line| !line.text.trim().is_empty());
                let preview = preview.as_ref().map_or("", |line| line.text.trim());
                if !draft.listed && preview.is_empty() && draft.files.is_empty() {
                    return None;
                }
                let preview = if !preview.is_empty() {
                    preview.to_owned()
                } else if draft.files.is_empty() {
                    "New thread".to_owned()
                } else {
                    format!(
                        "{} attachment{}",
                        draft.files.len(),
                        if draft.files.len() == 1 { "" } else { "s" }
                    )
                };
                Some(DraftRow {
                    id: draft.id.as_deref()?,
                    project: &target.project,
                    preview,
                    active: self.active.as_ref() == Some(target),
                    can_discard: !draft.sending && !draft.choosing,
                })
            })
            .collect()
    }

    pub(super) fn discard_draft(&mut self, project: String, id: &str) -> bool {
        let target = Target {
            project,
            thread: None,
        };
        if !self.drafts.get(&target).is_some_and(|draft| {
            draft.id.as_deref() == Some(id) && !draft.sending && !draft.choosing
        }) {
            return false;
        }
        self.drafts.remove(&target);
        if self.active.as_ref() == Some(&target) {
            self.drafts.insert(
                target,
                Draft {
                    id: Some(Uuid::new_v4().to_string()),
                    ..Draft::default()
                },
            );
            self.close_picker();
            return true;
        }
        false
    }

    pub(super) fn thread_id(&self) -> Option<&str> {
        self.active
            .as_ref()?
            .thread
            .as_deref()
            .or(self.current().id.as_deref())
    }

    pub(super) fn close_picker(&mut self) {
        self.model_picker.close();
    }

    pub(super) fn shortcut(&self, shortcut: Shortcut) -> Option<Message> {
        let message = match shortcut {
            Shortcut::ModelPicker => model_picker::Message::Toggle,
            Shortcut::ModelPickerJump(index) if self.model_picker.open => {
                model_picker::Message::Jump(index)
            }
            Shortcut::ModelPickerStep(forward) if self.model_picker.open => {
                model_picker::Message::Step(forward)
            }
            _ => return None,
        };
        Some(Message::ModelPicker(message))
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
            Message::ModelPicker(message) => {
                let Some(target) = self.active.clone() else {
                    return Action::None;
                };
                let picker_context = context.as_ref().and_then(Context::picker);
                let selection = &mut self.drafts.entry(target).or_default().selection;
                return match self.model_picker.update(message, selection, picker_context) {
                    model_picker::Action::None => Action::None,
                    model_picker::Action::Task(task) => {
                        Action::Task(task.map(Message::ModelPicker))
                    }
                    model_picker::Action::ToggleFavorite(model) => Action::ToggleFavorite(model),
                };
            }
            Message::Approval(message) => {
                return Action::Task(
                    self.approvals
                        .update(message, context.as_ref())
                        .map(Message::Approval),
                );
            }
            Message::Question(message) => {
                return Action::Task(
                    self.questions
                        .update(message, context.as_ref())
                        .map(Message::Question),
                );
            }
            Message::Attach => return self.attach(context.and_then(|context| context.directory)),
            Message::Picked { target, files } => {
                if let Some(draft) = self.drafts.get_mut(&target) {
                    draft.choosing = false;
                    match files {
                        Ok(files) => {
                            for file in files {
                                if draft.files.contains(&file) {
                                    continue;
                                }
                                if draft.files.len() == MAX_ATTACHMENTS {
                                    draft.error = Some(format!(
                                        "Select up to {MAX_ATTACHMENTS} attachments per message"
                                    ));
                                    break;
                                }
                                draft.files.push(file);
                            }
                        }
                        Err(error) => draft.error = Some(error),
                    }
                }
            }
            Message::RemoveAttachment(index) => {
                if let Some(draft) = self.edit()
                    && !draft.sending
                    && index < draft.files.len()
                {
                    draft.files.remove(index);
                    draft.error = None;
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

    fn attach(&mut self, directory: Option<&Path>) -> Action {
        let Some(target) = self.active.clone() else {
            return Action::None;
        };
        let draft = self.drafts.entry(target.clone()).or_default();
        if draft.sending || draft.choosing || draft.files.len() >= MAX_ATTACHMENTS {
            return Action::None;
        }
        draft.choosing = true;
        draft.error = None;
        let directory = directory.map(Path::to_owned);
        Action::Task(Task::perform(
            backend::blocking(move || {
                let mut dialog = rfd::FileDialog::new().set_title("Attach files");
                if let Some(directory) = directory {
                    dialog = dialog.set_directory(directory);
                }
                Ok(dialog.pick_files().unwrap_or_default())
            }),
            move |files| Message::Picked { target, files },
        ))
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
        draft.files.clear();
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
        if draft.sending
            || draft.choosing
            || (prompt.is_empty() && draft.files.is_empty())
            || is_running(context.thread)
        {
            return Action::None;
        }
        let Some(picker) = context.picker() else {
            return Action::None;
        };
        if draft.selection.permission_error(picker).is_some() {
            return Action::None;
        }
        let Some((model, options)) = draft.selection.request(picker) else {
            return Action::None;
        };
        draft.sending = true;
        draft.error = None;
        let session = context.session.clone();
        let title_model = context.title_model.map(str::to_owned);
        let request = MessageTarget {
            project_id: target.project.clone(),
            thread_id: target.thread.clone(),
            draft_id: draft.id.clone(),
        };
        let text = prompt.clone();
        let files = draft.files.clone();
        Action::Task(Task::perform(
            backend::blocking(move || {
                session.send_with_attachments(request, model, text, options, title_model, files)
            }),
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
        self.approvals.sync(thread);
        self.questions.sync(thread);
        if let Some(draft) = self
            .active
            .as_ref()
            .and_then(|target| self.drafts.get_mut(target))
            && !is_running(thread)
        {
            draft.stopping = false;
        }
    }
}

fn is_running(thread: Option<&Thread>) -> bool {
    thread
        .and_then(|thread| thread.runs.last())
        .is_some_and(|run| run.status.is_active())
}
