use ice::client::QueueUpdate;
use ice::orchestration::{Attachment, Thread};
use iced::{Task, widget::text_editor};
use uuid::Uuid;

use super::{
    Action, Composer, Context, Draft, DraftFile, Message, Service, Target, i18n,
    skill_text::DraftText,
};

pub(super) struct Edit {
    pub(super) id: Uuid,
    pub(super) retained: Vec<Attachment>,
    original_text: String,
    original_files: Vec<Attachment>,
    // Keep the complete editor, including its cursor, mentions and undo history.
    draft_text: DraftText,
    draft_files: Vec<DraftFile>,
    references: Vec<ice::prompt_context::Reference>,
}

impl Edit {
    pub(super) fn current(&self, thread: &Thread) -> bool {
        thread.metadata.archived_at.is_none()
            && thread.queued.iter().any(|item| {
                let run = &item.run;
                run.id == self.id
                    && !run.is_system_delivery()
                    && run.prompt == self.original_text
                    && run.attachments == self.original_files
            })
    }
}

impl Draft {
    pub(super) fn attachment_count(&self) -> usize {
        self.files.len()
            + self
                .queue_edit
                .as_ref()
                .map_or(0, |edit| edit.retained.len())
    }

    pub(super) fn all_files(&self) -> impl Iterator<Item = &DraftFile> {
        self.files
            .iter()
            .chain(
                self.pending
                    .iter()
                    .flat_map(|pending| &pending.preview.files),
            )
            .chain(self.queue_edit.iter().flat_map(|edit| &edit.draft_files))
    }

    pub(super) fn saving_queue_edit(&self) -> bool {
        self.queue_edit.is_some() && self.sending
    }

    pub(super) fn can_edit_queue(&self) -> bool {
        !self.sending
            && !self.choosing
            && self.pending.is_none()
            && self.compact_request.is_none()
            && self.queue_request.is_none()
            && self.queue_edit.is_none()
    }

    fn restore_draft(&mut self) {
        if let Some(edit) = self.queue_edit.take() {
            self.text = edit.draft_text;
            self.files = edit.draft_files;
            self.references = edit.references;
            self.skill_request = None;
        }
    }
}

impl Composer {
    pub(super) fn edit_queued(&mut self, context: Option<&Context<'_>>, id: Uuid) -> Action {
        let Some(thread) = context.and_then(|context| context.thread) else {
            return Action::None;
        };
        if self.sending_queued
            || thread.metadata.archived_at.is_some()
            || self.thread_id() != Some(thread.id.as_str())
            || !self.current().can_edit_queue()
        {
            return Action::None;
        }
        let Some(item) = thread
            .queued
            .iter()
            .find(|item| item.run.id == id && !item.run.is_system_delivery())
        else {
            return Action::None;
        };
        let Some(draft) = self.edit() else {
            return Action::None;
        };
        draft.queue_edit = Some(Edit {
            id: item.run.id,
            retained: item.run.attachments.clone(),
            original_text: item.run.prompt.clone(),
            original_files: item.run.attachments.clone(),
            draft_text: std::mem::take(&mut draft.text),
            draft_files: std::mem::take(&mut draft.files),
            references: std::mem::take(&mut draft.references),
        });
        let (text, references) = ice::prompt_context::extract(&item.run.prompt);
        draft.references = references;
        draft
            .text
            .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
                text.into(),
            )));
        draft.skill_request = None;
        self.model_picker.close();
        self.suggestions = None;
        Action::Task(self.focus())
    }

    pub(super) fn cancel_queue_edit(&mut self, id: Uuid) -> Action {
        let Some(draft) = self.edit() else {
            return Action::None;
        };
        if draft.queue_edit.as_ref().is_none_or(|edit| edit.id != id) || draft.choosing {
            return Action::None;
        }
        draft.restore_draft();
        self.suggestions = None;
        self.prune_thumbnails();
        Action::Task(self.focus())
    }

    pub(super) fn update_queued(
        &mut self,
        context: Option<&Context<'_>>,
        id: Uuid,
        remove: bool,
    ) -> Action {
        let Some(context) = context else {
            return Action::warning(i18n::composer().workspace_unavailable);
        };
        let Some(target) = self.active.clone() else {
            return Action::None;
        };
        let Some(thread) = context.thread.filter(|thread| {
            target.thread.as_deref() == Some(&thread.id) && thread.metadata.archived_at.is_none()
        }) else {
            return Action::warning(i18n::composer().queue_changed);
        };
        let draft = self.drafts.entry(target.clone()).or_default();
        if self.sending_queued || draft.queue_request.is_some() {
            return Action::None;
        }
        let update = if remove {
            if draft.queue_edit.as_ref().is_some_and(|edit| edit.id == id)
                || !thread
                    .queued
                    .iter()
                    .any(|item| item.run.id == id && !item.run.is_system_delivery())
            {
                return Action::None;
            }
            QueueUpdate::Cancel
        } else {
            let Some(edit) = &draft.queue_edit else {
                return Action::None;
            };
            if edit.id != id || !edit.current(thread) {
                return Action::warning(i18n::composer().queue_changed);
            }
            if !draft
                .references
                .iter()
                .all(ice::prompt_context::Reference::fits_wire)
            {
                return Action::warning(i18n::composer().reference_long);
            }
            let text = ice::prompt_context::compose(&draft.text.prompt(), &draft.references);
            if draft.choosing || (text.trim().is_empty() && draft.attachment_count() == 0) {
                return Action::None;
            }
            draft.sending = true;
            self.suggestions = None;
            QueueUpdate::Edit {
                text,
                retained: edit.retained.clone(),
                files: draft
                    .files
                    .iter()
                    .map(|file| file.path().to_owned())
                    .collect(),
            }
        };
        draft.queue_request = Some(id);
        let thread = thread.id.clone();
        let task = match context.service {
            Service::Local(session) => {
                let session = session.to_owned_service();
                Task::future(ice_desktop_platform::blocking(move || {
                    session.update_queued(&thread, id, update)
                }))
            }
            Service::Remote(remote) => {
                let remote = remote.clone();
                Task::future(async move {
                    remote
                        .update_queued(&thread, id, update)
                        .await
                        .map_err(|error| error.to_string())
                })
            }
        };
        Action::Task(task.map(move |result| Message::QueueUpdated {
            target: target.clone(),
            queued: id,
            result,
        }))
    }

    pub(super) fn queue_updated(
        &mut self,
        target: Target,
        id: Uuid,
        result: Result<(), String>,
    ) -> Action {
        let Some(draft) = self
            .drafts
            .get_mut(&target)
            .filter(|draft| draft.queue_request == Some(id))
        else {
            return Action::None;
        };
        draft.queue_request = None;
        let saving = draft.queue_edit.as_ref().is_some_and(|edit| edit.id == id);
        if saving {
            draft.sending = false;
        }
        if let Err(error) = result {
            return Action::error(i18n::composer().queue_update_failed, error);
        }
        if saving {
            draft.restore_draft();
            self.prune_thumbnails();
            if self.active.as_ref() == Some(&target) {
                return Action::Task(self.focus());
            }
        }
        Action::None
    }
}
