use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use ice::client::ChatService;
use ice::client::{MAX_ATTACHMENTS, MessageTarget, OutgoingMessage};
use ice::orchestration::{ModelSelection, Run, Thread, Workspace, compact_command, timestamp};
use ice::prompt_context::{self, Reference};
use ice::provider::DispatchMode;
use ice::provider::ProviderCatalogs;
use iced::{
    Task,
    widget::{image::Handle as ImageHandle, text_editor},
};
use uuid::Uuid;

use ice_desktop_client::{file_mention, gallery, preferences::FollowUpBehavior};
use ice_desktop_i18n as i18n;
use ice_ui::{brand, motion, scrolling, shortcuts::Shortcut, style};
pub use view::ViewSettings;

mod approval;
mod citation;
#[cfg(windows)]
use ice_desktop_platform::clipboard;

mod model_picker;
mod popup;
mod preedit;
pub mod primary_action;
mod prompt;
mod queue;

mod skill_text;
mod stash;
mod suggestions;
pub use model_picker::Defaults;

mod questions;
mod view;

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct Target {
    project: String,
    thread: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Message {
    Stash,
    ToggleStash,
    RestoreStash(Uuid),
    DeleteStash(Uuid),
    Comment(usize, String),
    Citation(citation::Event),
    OpenCitation(String),
    ResolveRestoredSkills(Target),
    RemoveReference(usize),
    Edit(text_editor::Action),
    Undo,
    Redo,
    Recall {
        newer: bool,
    },
    CopyFileSelection {
        cut: bool,
    },
    #[cfg(windows)]
    SetText(String),
    Suggest(suggestions::Event),
    FeedbackResult(Target, String, Result<String, String>),
    ModelPicker(model_picker::Message),
    CompactContext(Uuid),
    CompactSubmitted {
        target: Target,
        request: Uuid,
        result: Result<(), String>,
    },
    Approval(approval::Message),
    Question(questions::Message),
    Attach,
    #[cfg(windows)]
    PasteFiles(clipboard::Source),
    Picked {
        target: Target,
        files: Result<Vec<DraftFile>, String>,
    },
    ThumbnailLoaded {
        path: PathBuf,
        result: Result<ImageHandle, String>,
    },
    RemoveAttachment(usize),
    PreviewImage(usize),
    Send,
    SendAlternate,
    EditQueued(Uuid),
    SaveQueued(Uuid),
    CancelQueueEdit(Uuid),
    RemoveQueued(Uuid),
    RemoveRetained(Uuid),
    QueueUpdated {
        target: Target,
        queued: Uuid,
        result: Result<(), String>,
    },
    SendQueued {
        queued: Uuid,
        target: Option<Uuid>,
    },
    ResumeQueue(Uuid),
    QueuedSent(Result<(), String>),
    Stop(Uuid),
    Sent {
        target: Target,
        prompt: String,
        result: Result<String, String>,
    },
    Stopped {
        target: Target,
        run: Uuid,
        result: Result<(), String>,
    },
}

pub enum Action {
    None,
    Task(Task<Message>),
    Notify(Notice, Task<Message>),
    Submitting(String, Task<Message>),
    Sent(String),
    SideChat {
        prompt: String,
        files: Vec<DraftFile>,
    },
    Preview(gallery::Selection),
    ToggleFavorite(ModelSelection),
}

pub enum Notice {
    Warning(String),
    Error { title: &'static str, detail: String },
}

impl Action {
    fn warning(message: impl Into<String>) -> Self {
        Self::Notify(Notice::Warning(message.into()), Task::none())
    }

    fn error(title: &'static str, detail: String) -> Self {
        Self::Notify(Notice::Error { title, detail }, Task::none())
    }
}

#[derive(Clone, Copy)]
pub enum Service<'a> {
    Local(&'a dyn ChatService),
    Remote(&'a ice_desktop_client::remote::Remote),
}

pub struct Context<'a> {
    pub service: Service<'a>,
    pub catalog: Option<&'a ProviderCatalogs>,
    pub thread: Option<&'a Thread>,
    pub favorites: &'a [ModelSelection],
    pub side_chat: bool,
    pub follow_up_behavior: FollowUpBehavior,
    pub slash_skills: bool,
    pub title_model: Option<&'a str>,
    pub directory: Option<&'a Path>,
    pub defaults: Defaults<'a>,
}

impl<'a> Context<'a> {
    fn usage_limits(&self, draft: &Draft) -> Option<String> {
        let (model, _) = draft.selection.request(self.picker()?)?;
        let limits = self
            .catalog?
            .get(&model.instance_id)?
            .runtime
            .usage_limits
            .as_ref()?;
        let locale = i18n::current();
        Some(
            limits
                .windows
                .iter()
                .map(|w| {
                    locale.usage_limit_window(&w.label, w.used_percent, w.resets_at.as_deref())
                })
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }

    fn picker(&self) -> Option<model_picker::Context<'a>> {
        model_picker::Context::available(self.catalog, self.thread, self.favorites, self.defaults)
    }
}

pub use ice_desktop_platform::DraftFile;

#[derive(Default)]
struct Draft {
    workspace_strategy: Option<ice::client::WorkspaceStrategy>,
    references: Vec<Reference>,
    fresh_context: bool,
    command_notice: Option<String>,
    id: Option<String>,
    text: skill_text::DraftText,
    skill_request: Option<Uuid>,
    files: Vec<DraftFile>,
    choosing: bool,
    queue_edit: Option<queue::Edit>,
    queue_request: Option<Uuid>,
    selection: model_picker::Selection,
    sending: bool,
    pending: Option<PendingSubmission>,
    // The command can succeed before the new thread reaches the sidebar.
    awaiting_thread: bool,
    compact_request: Option<Uuid>,
    stopping: Option<Uuid>,
}

use ice_desktop_client::PendingMessage;

struct PendingSubmission {
    references: Vec<Reference>,
    preview: PendingMessage,
    original: skill_text::DraftText,
    confirmed: bool,
}

impl Draft {
    fn is_stopping(&self, run: &Run) -> bool {
        self.stopping == Some(run.id) || run.stop_requested
    }

    fn can_steer(
        &self,
        run: &ice::orchestration::Run,
        selection: Option<(&ModelSelection, &ice::orchestration::TurnOptions)>,
        catalogs: Option<&ProviderCatalogs>,
        prompt: &str,
    ) -> bool {
        let Some((model, options)) = selection else {
            return false;
        };
        !self.is_stopping(run)
            && !self.fresh_context
            && !(self.files.is_empty() && compact_command(prompt))
            && catalogs
                .and_then(|catalog| catalog.get(&run.model.instance_id))
                .is_some_and(|provider| run.steer_compatible(model, options, provider.driver))
            && (run.status == ice::orchestration::RunStatus::Starting
                || run.provider_turn_id.is_some())
    }

    fn preview(&self) -> Option<String> {
        if let Some(line) = self.text.lines().find(|line| !line.text.trim().is_empty()) {
            return Some(line.text.trim().to_owned());
        }
        self.references
            .first()
            .map(|reference| reference.label().to_owned())
            .or_else(|| {
                (!self.files.is_empty())
                    .then(|| i18n::current().draft_attachments(self.files.len()))
            })
    }
}

pub use ice_desktop_client::DraftRow;

pub struct Composer {
    citation: Option<citation::Editor>,
    stash: Vec<stash::Entry>,
    stash_open: bool,
    pub command_modifier: bool,
    id_prefix: Option<String>,
    active: Option<Target>,
    // The open draft keeps the sidebar preview it had when it was selected.
    active_draft_preview: Option<String>,
    drafts: HashMap<Target, Draft>,
    thumbnails: HashMap<PathBuf, ImageHandle>,
    pending_thumbnails: HashSet<PathBuf>,
    sending_queued: bool,
    empty: Draft,
    model_picker: model_picker::ModelPicker,
    suggestions: Option<suggestions::Menu>,
    closing_suggestions: Option<suggestions::Menu>,
    suggestions_presence: motion::Presence,
    inventory_cache: suggestions::InventoryCache,
    approvals: approval::Panel,
    questions: questions::Panel,
}

impl Default for Composer {
    fn default() -> Self {
        Self {
            citation: None,
            stash: Vec::new(),
            stash_open: false,
            command_modifier: false,
            id_prefix: None,
            active: None,
            active_draft_preview: None,
            drafts: HashMap::new(),
            thumbnails: HashMap::new(),
            pending_thumbnails: HashSet::new(),
            sending_queued: false,
            empty: Draft::default(),
            model_picker: model_picker::ModelPicker::default(),
            suggestions: None,
            closing_suggestions: None,
            suggestions_presence: motion::Presence::closed(motion::SpringParams::SNAPPY),
            inventory_cache: suggestions::InventoryCache::default(),
            approvals: approval::Panel::default(),
            questions: questions::Panel::default(),
        }
    }
}

pub fn file_mention(path: String) -> String {
    file_mention::FileMention::new(path).source()
}

impl Composer {
    pub fn with_id_prefix(prefix: impl Into<String>) -> Self {
        let prefix = prefix.into();
        let model_picker = model_picker::ModelPicker::with_id_prefix(prefix.clone());
        Self {
            id_prefix: Some(prefix),
            model_picker,
            ..Self::default()
        }
    }

    pub fn widget_id(&self, base: &'static str) -> iced::widget::Id {
        match &self.id_prefix {
            Some(prefix) => iced::widget::Id::from(format!("{prefix}-{base}")),
            None => iced::widget::Id::from(base),
        }
    }

    pub fn is_animating(&self) -> bool {
        self.approvals.is_animating()
            || self.questions.is_animating()
            || self.suggestions_presence.is_animating()
    }

    pub fn advance_motion(&mut self, dt: f32) {
        self.approvals.advance_motion(dt);
        self.questions.advance_motion(dt);
        self.suggestions_presence.step(dt);
        if self.suggestions_presence.is_dismissed() {
            self.closing_suggestions = None;
        }
    }

    fn sync_suggestions_motion(&mut self, previous: Option<suggestions::Menu>) {
        match (previous, self.suggestions.is_some()) {
            (None, true) => {
                self.closing_suggestions = None;
                self.suggestions_presence.restart_open();
            }
            (Some(menu), false) => {
                if motion::is_enabled() {
                    self.closing_suggestions = Some(menu);
                    self.suggestions_presence.hide();
                } else {
                    self.closing_suggestions = None;
                    self.suggestions_presence.snap(false);
                }
            }
            (Some(_), true) => {
                self.closing_suggestions = None;
            }
            (None, false) => {}
        }
    }

    pub fn insert_thread(
        &mut self,
        environment: &ice::environment::EnvironmentIdentity,
        thread: &Thread,
    ) -> Task<Message> {
        let Some(draft) = self.edit() else {
            return Task::none();
        };
        draft.text.insert_thread(environment, thread);
        let previous = self.suggestions.take();
        self.sync_suggestions_motion(previous);
        self.focus()
    }

    pub fn append_file(&mut self, path: String) -> Task<Message> {
        let Some(draft) = self.edit() else {
            return Task::none();
        };
        draft.text.append_file(path);
        let previous = self.suggestions.take();
        self.sync_suggestions_motion(previous);
        self.focus()
    }

    pub fn append_text(&mut self, text: String) -> Task<Message> {
        let Some(draft) = self.edit() else {
            return Task::none();
        };
        draft.text.append_text(text);
        let previous = self.suggestions.take();
        self.sync_suggestions_motion(previous);
        self.focus()
    }

    pub fn add_reference(&mut self, reference: Reference) -> Task<Message> {
        self.commit_citation();
        let Some(draft) = self.edit() else {
            return Task::none();
        };
        draft.references.push(reference);
        self.stash_open = false;
        let previous = self.suggestions.take();
        self.sync_suggestions_motion(previous);
        self.focus()
    }

    pub fn can_restore_in_place(&self) -> bool {
        let draft = self.current();
        draft.can_edit_queue()
            && draft.text.text().is_empty()
            && draft.files.is_empty()
            && draft.references.is_empty()
            && !draft.fresh_context
    }

    pub fn can_edit_history(&self) -> bool {
        self.current().can_edit_queue()
    }

    /// A fork can finish after navigation or before its first workspace snapshot.
    /// Seed only the new thread and leave the active composer and its focus alone.
    pub fn restore_edit_draft(
        &mut self,
        workspace: &Workspace,
        project: String,
        thread: String,
        prompt: &str,
        files: Vec<DraftFile>,
    ) -> Task<Message> {
        let target = Target {
            project,
            thread: Some(thread),
        };
        let draft = self.drafts.entry(target.clone()).or_default();
        if !draft.can_edit_queue() || draft.preview().is_some() {
            return Task::none();
        }
        draft.awaiting_thread = target
            .thread
            .as_ref()
            .is_some_and(|id| !workspace.threads.contains_key(id));
        let (text, references) = prompt_context::extract(prompt);
        draft.references = references;
        draft.text = Default::default();
        if !text.is_empty() {
            draft.text.restore_prompt(text);
        }
        match self.update_message(
            Message::Picked {
                target,
                files: Ok(files),
            },
            None,
        ) {
            Action::Task(task) => task,
            _ => Task::none(),
        }
    }

    pub fn seed_and_send(
        &mut self,
        prompt: String,
        files: Vec<DraftFile>,
        context: Option<Context<'_>>,
    ) -> Action {
        let Some(draft) = self.edit() else {
            return Action::None;
        };
        let (prompt, references) = prompt_context::extract(&prompt);
        draft.references = references;
        draft.text = Default::default();
        if !prompt.is_empty() {
            draft.text.append_text(prompt);
        }
        draft.files = files;
        let is_empty = draft.text.text().trim().is_empty()
            && draft.files.is_empty()
            && draft.references.is_empty();
        self.suggestions = None;
        if is_empty {
            return Action::Task(self.focus());
        }
        match context {
            Some(context) => self.send(context, false),
            None => Action::Task(self.focus()),
        }
    }

    pub fn focus_restored_draft(&self) -> Task<Message> {
        if let Some(target) = &self.active
            && self.current().text.text().contains('$')
        {
            return Task::batch([
                self.focus(),
                Task::done(Message::ResolveRestoredSkills(target.clone())),
            ]);
        }
        self.focus()
    }

    pub fn focus(&self) -> Task<Message> {
        iced::widget::operation::focus(self.widget_id(view::EDITOR))
    }

    pub fn select(&mut self, project: Option<&str>, thread: Option<&str>) {
        // A newly created thread can appear in the sidebar before its send task returns.
        let thread = thread.filter(|id| {
            !project.is_some_and(|project| {
                self.drafts
                    .get(&Target {
                        project: project.into(),
                        thread: None,
                    })
                    .and_then(|draft| draft.pending.as_ref())
                    .is_some_and(|pending| pending.preview.thread == *id)
            })
        });
        if self
            .active
            .as_ref()
            .map(|target| (target.project.as_str(), target.thread.as_deref()))
            != project.map(|project| (project, thread))
        {
            self.commit_citation();
            self.active = project.map(|project| Target {
                project: project.to_owned(),
                thread: thread.map(str::to_owned),
            });
            self.active_draft_preview = None;
            self.stash_open = false;
            if let Some(target) = &self.active
                && target.thread.is_none()
            {
                let draft = self.drafts.entry(target.clone()).or_default();
                draft.id.get_or_insert_with(|| Uuid::new_v4().to_string());
                self.active_draft_preview = draft.preview();
            }
            self.suggestions = None;
            self.closing_suggestions = None;
            self.suggestions_presence.snap(false);
            self.model_picker.close();
            self.approvals = approval::Panel::default();
            self.questions = questions::Panel::default();
        }
    }

    pub fn draft_rows(&self, has_terminal: impl Fn(&str) -> bool) -> Vec<DraftRow<'_>> {
        self.drafts
            .iter()
            .filter_map(|(target, draft)| {
                if target.thread.is_some() {
                    return None;
                }
                let id = draft.id.as_deref()?;
                let active = self.active.as_ref() == Some(target);
                let preview = if active {
                    self.active_draft_preview.clone()
                } else {
                    draft.preview()
                };
                let preview = preview.or_else(|| {
                    has_terminal(id).then(|| i18n::workbench().draft_terminal.to_owned())
                })?;
                Some(DraftRow {
                    id,
                    project: &target.project,
                    preview,
                    active,
                    can_discard: !draft.sending && !draft.choosing,
                })
            })
            .collect()
    }

    pub fn discard_draft(&mut self, project: String, id: &str) -> bool {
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
        self.prune_thumbnails();
        if self.active.as_ref() == Some(&target) {
            self.drafts.insert(
                target,
                Draft {
                    id: Some(Uuid::new_v4().to_string()),
                    ..Draft::default()
                },
            );
            self.active_draft_preview = None;
            self.close_picker();
            return true;
        }
        false
    }

    pub fn has_draft_id(&self, id: &str) -> bool {
        self.drafts
            .values()
            .any(|draft| draft.id.as_deref() == Some(id))
    }

    pub fn thread_id(&self) -> Option<&str> {
        self.active
            .as_ref()?
            .thread
            .as_deref()
            .or(self.current().id.as_deref())
    }

    pub fn picker_open(&self) -> bool {
        self.model_picker.open
    }

    pub fn pending(&self) -> Option<&PendingMessage> {
        self.current()
            .pending
            .as_ref()
            .map(|pending| &pending.preview)
    }

    pub fn cached_skills<'a>(
        &'a self,
        preferred_instance: Option<&str>,
        preferred_cwd: Option<&Path>,
    ) -> Vec<&'a ice::provider::inventory::Skill> {
        let mut prioritized = Vec::new();
        let mut instance_matches = Vec::new();
        let mut others = Vec::new();
        for (key, skill) in self.inventory_cache.skills() {
            let same_instance = preferred_instance == Some(key.instance_id());
            let same_cwd = preferred_cwd == Some(key.cwd());
            if same_instance && same_cwd {
                prioritized.push(skill);
            } else if same_instance {
                instance_matches.push(skill);
            } else {
                others.push(skill);
            }
        }
        prioritized.extend(instance_matches);
        prioritized.extend(others);
        prioritized
    }

    pub fn close_picker(&mut self) {
        self.model_picker.close();
    }

    pub fn shortcut(&self, shortcut: Shortcut) -> Option<Message> {
        let message = match shortcut {
            Shortcut::ModelPicker => model_picker::Message::Toggle,
            Shortcut::NumberedJump(index) if self.model_picker.open => {
                model_picker::Message::Jump(index)
            }
            Shortcut::ModelPickerStep(forward) if self.model_picker.open => {
                model_picker::Message::Step(forward)
            }
            _ => return None,
        };
        Some(Message::ModelPicker(message))
    }

    #[cfg(any(windows, test, feature = "test-support"))]
    pub fn text(&self) -> String {
        self.current().text.text()
    }

    pub fn workspace_strategy(&self, project: &str) -> Option<&ice::client::WorkspaceStrategy> {
        let target = self
            .active
            .as_ref()
            .filter(|target| target.thread.is_none() && target.project == project);
        let draft = match target {
            Some(target) => self.drafts.get(target),
            None => self.drafts.get(&Target {
                project: project.to_owned(),
                thread: None,
            }),
        }?;
        draft.workspace_strategy.as_ref()
    }

    pub fn set_workspace_strategy(&mut self, strategy: ice::client::WorkspaceStrategy) {
        if self
            .active
            .as_ref()
            .is_some_and(|target| target.thread.is_none())
            && let Some(draft) = self.edit()
            && !draft.sending
        {
            draft.workspace_strategy = Some(strategy);
        }
    }

    fn current(&self) -> &Draft {
        self.active
            .as_ref()
            .and_then(|target| self.drafts.get(target))
            .unwrap_or(&self.empty)
    }

    fn edit(&mut self) -> Option<&mut Draft> {
        let draft = self.drafts.entry(self.active.clone()?).or_default();
        (!draft.saving_queue_edit()).then_some(draft)
    }

    pub fn update(&mut self, message: Message, context: Option<Context<'_>>) -> Action {
        let previous = self.suggestions.clone();
        let action = self.update_message(message, context);
        self.sync_suggestions_motion(previous);
        action
    }

    fn update_message(&mut self, message: Message, context: Option<Context<'_>>) -> Action {
        if self.citation.is_some()
            && matches!(
                message,
                Message::Stash
                    | Message::RestoreStash(_)
                    | Message::RemoveReference(_)
                    | Message::EditQueued(_)
                    | Message::CancelQueueEdit(_)
                    | Message::SaveQueued(_)
                    | Message::Send
                    | Message::SendAlternate
                    | Message::Undo
                    | Message::Redo
                    | Message::Recall { .. }
            )
        {
            self.commit_citation();
        }
        match message {
            Message::Citation(event) => return self.update_citation(event),
            Message::Stash
            | Message::RestoreStash(_)
            | Message::DeleteStash(_)
            | Message::ToggleStash => return self.update_stash(message),
            Message::Comment(index, value) => {
                if let Some(reference) = self
                    .edit()
                    .and_then(|draft| draft.references.get_mut(index))
                {
                    reference.set_comment(value);
                }
            }
            Message::OpenCitation(_) => {}
            Message::RemoveReference(index) => {
                if let Some(draft) = self.edit()
                    && index < draft.references.len()
                {
                    draft.references.remove(index);
                }
            }
            #[cfg(windows)]
            Message::SetText(value) => {
                let resolve = value.contains('$');
                if let Some(draft) = self.edit() {
                    draft.text.checkpoint();
                    draft.text.perform(text_editor::Action::SelectAll);
                    draft
                        .text
                        .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
                            std::sync::Arc::new(value),
                        )));
                }
                return self.after_text_edit(context.as_ref(), resolve);
            }
            Message::CopyFileSelection { cut } => {
                let Some(draft) = self.edit() else {
                    return Action::None;
                };
                if let Some(source) = draft.text.selected_source() {
                    if cut {
                        draft.text.checkpoint();
                        draft
                            .text
                            .perform(text_editor::Action::Edit(text_editor::Edit::Delete));
                        self.suggestions = None;
                    }
                    return Action::Task(iced::clipboard::write(source));
                }
            }
            Message::Undo | Message::Redo => {
                if let Some(draft) = self.edit()
                    && draft
                        .text
                        .restore_edit(matches!(message, Message::Redo), &mut draft.references)
                {
                    draft.skill_request = None;
                    self.suggestions = None;
                }
            }
            Message::ResolveRestoredSkills(target) => {
                if self.active.as_ref() == Some(&target) {
                    return self.after_text_edit(context.as_ref(), true);
                }
            }
            Message::Recall { newer } => {
                let thread = context.as_ref().and_then(|ctx| ctx.thread);
                if let Some(draft) = self.edit()
                    && draft.files.is_empty()
                    && (draft.references.is_empty() || draft.text.is_recalled())
                    && draft.queue_edit.is_none()
                    && let Some(resolve) = draft.text.recall(thread, newer, &mut draft.references)
                {
                    draft.skill_request = None;
                    if resolve {
                        return self.after_text_edit(context.as_ref(), true);
                    }
                }
            }
            Message::Edit(action) => {
                let resolve = self.current().text.commits_mention(&action);
                if let Some(draft) = self.edit() {
                    draft.text.edit(action);
                }
                return self.after_text_edit(context.as_ref(), resolve);
            }
            Message::FeedbackResult(target, prompt, result) => {
                if let Some(draft) = self.drafts.get_mut(&target) {
                    draft.sending = false;
                    match result {
                        Ok(id) => {
                            if draft.text.prompt().trim() == prompt {
                                draft.text = Default::default();
                            }
                            draft.command_notice = Some(i18n::current().feedback_sent(&id));
                        }
                        Err(error) => {
                            return Action::error(i18n::composer().feedback_failed, error);
                        }
                    }
                }
            }
            Message::Suggest(event) => {
                return self.update_suggestions(event, context);
            }
            Message::CompactContext(expected_run) => {
                return context.map_or_else(
                    || Action::warning(i18n::composer().workspace_unavailable),
                    |context| self.compact_context(context, expected_run),
                );
            }
            Message::CompactSubmitted {
                target,
                request,
                result,
            } => {
                // The thread update can arrive before or after the dispatch response.
                if let Err(error) = result
                    && let Some(draft) = self.drafts.get_mut(&target)
                    && draft.compact_request == Some(request)
                {
                    draft.compact_request = None;
                    return Action::error(i18n::composer().context_compact_failed, error);
                }
            }
            Message::ModelPicker(message) => {
                self.suggestions = None;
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
            Message::Attach => {
                return self.attach(
                    context
                        .filter(|c| matches!(c.service, Service::Local(_)))
                        .and_then(|context| context.directory),
                );
            }
            #[cfg(windows)]
            Message::PasteFiles(source) => {
                let Some(target) = self.active.clone() else {
                    return Action::None;
                };
                let draft = self.drafts.entry(target.clone()).or_default();
                if context.is_none() {
                    return Action::warning(i18n::composer().connect_env_to_paste);
                } else if draft.attachment_count() >= MAX_ATTACHMENTS {
                    return Action::warning(i18n::current().max_attachments_error(MAX_ATTACHMENTS));
                } else if !draft.sending && !draft.choosing {
                    draft.choosing = true;
                    return Action::Task(Task::perform(
                        ice_desktop_platform::blocking(move || source.read()),
                        move |files| Message::Picked { target, files },
                    ));
                }
            }
            Message::Picked { target, files } => {
                let mut loads = Vec::new();
                if let Some(draft) = self.drafts.get_mut(&target) {
                    draft.choosing = false;
                    match files {
                        Ok(files) => {
                            for file in files {
                                if draft
                                    .files
                                    .iter()
                                    .any(|existing| existing.path() == file.path())
                                {
                                    continue;
                                }
                                if draft.attachment_count() >= MAX_ATTACHMENTS {
                                    let warning =
                                        i18n::current().max_attachments_error(MAX_ATTACHMENTS);
                                    return Action::Notify(
                                        Notice::Warning(warning),
                                        Task::batch(loads),
                                    );
                                }
                                if file.is_image() {
                                    let path = file.path().to_path_buf();
                                    if !self.thumbnails.contains_key(&path)
                                        && self.pending_thumbnails.insert(path.clone())
                                    {
                                        let decode_path = path.clone();
                                        loads.push(Task::perform(
                                            async move {
                                                tokio::task::spawn_blocking(move || {
                                                    ice_desktop_client::images::decode_thumbnail(
                                                        &decode_path,
                                                        160,
                                                        160,
                                                        true,
                                                    )
                                                })
                                                .await
                                                .map_err(|error| error.to_string())?
                                            },
                                            move |result| Message::ThumbnailLoaded { path, result },
                                        ));
                                    }
                                }
                                draft.files.push(file);
                            }
                        }
                        Err(error) => return Action::error(i18n::composer().attach_failed, error),
                    }
                }
                if !loads.is_empty() {
                    return Action::Task(Task::batch(loads));
                }
            }
            Message::ThumbnailLoaded { path, result } => {
                self.pending_thumbnails.remove(&path);
                if let Ok(handle) = result
                    && self.references_path(&path)
                {
                    if self.thumbnails.len() >= 32 {
                        self.prune_thumbnails();
                    }
                    self.thumbnails.insert(path, handle);
                }
            }
            Message::PreviewImage(index) => {
                let files = &self.current().files;
                if !files.get(index).is_some_and(DraftFile::is_image) {
                    return Action::None;
                }
                let mut items = Vec::new();
                let mut position = 0;
                for (attachment, file) in
                    files.iter().enumerate().filter(|(_, file)| file.is_image())
                {
                    if attachment == index {
                        position = items.len();
                    }
                    let path = file.path();
                    items.push(gallery::Item {
                        name: path
                            .file_name()
                            .unwrap_or(path.as_os_str())
                            .to_string_lossy()
                            .into_owned(),
                        source: gallery::Source::Draft(file.clone()),
                    });
                }
                return Action::Preview(gallery::Selection {
                    items: items.into(),
                    index: position,
                });
            }
            Message::RemoveAttachment(index) => {
                if let Some(draft) = self.edit()
                    && !draft.sending
                    && index < draft.files.len()
                {
                    draft.files.remove(index);
                    self.prune_thumbnails();
                }
            }
            Message::EditQueued(id) => return self.edit_queued(context.as_ref(), id),
            Message::SaveQueued(id) => return self.update_queued(context.as_ref(), id, false),
            Message::CancelQueueEdit(id) => return self.cancel_queue_edit(id),
            Message::RemoveRetained(id) => {
                if let Some(edit) = self.edit().and_then(|draft| draft.queue_edit.as_mut()) {
                    edit.retained.retain(|file| file.id != id);
                }
            }
            Message::RemoveQueued(id) => return self.update_queued(context.as_ref(), id, true),
            Message::QueueUpdated {
                target,
                queued,
                result,
            } => {
                return self.queue_updated(target, queued, result);
            }
            Message::Send | Message::SendAlternate => {
                return context.map_or_else(
                    || Action::warning(i18n::composer().workspace_unavailable),
                    |context| self.send(context, matches!(message, Message::SendAlternate)),
                );
            }
            Message::SendQueued { queued, .. } | Message::ResumeQueue(queued) => {
                let Some(context) = context else {
                    return Action::warning(i18n::composer().workspace_unavailable);
                };
                let Some(thread) = context.thread else {
                    return Action::None;
                };
                let resume = matches!(message, Message::ResumeQueue(_));
                let target = if let Message::SendQueued { target, .. } = message {
                    if !thread
                        .queued
                        .iter()
                        .any(|item| item.run.id == queued && !item.run.is_system_delivery())
                    {
                        return Action::None;
                    }
                    target
                } else {
                    if !ice_delivery::can_resume(thread)
                        || thread
                            .queued
                            .first()
                            .is_none_or(|first| first.run.id != queued)
                    {
                        return Action::None;
                    }
                    None
                };
                if self.sending_queued
                    || active_run(Some(thread)).is_some_and(|run| self.current().is_stopping(run))
                    || self.current().queue_request.is_some()
                    || self
                        .current()
                        .queue_edit
                        .as_ref()
                        .is_some_and(|edit| edit.id == queued)
                {
                    return Action::None;
                }
                self.sending_queued = true;
                let thread_id = thread.id.clone();
                let send = match context.service {
                    Service::Local(session) => {
                        let session = session.to_owned_service();
                        Task::future(async move {
                            if resume {
                                session.resume_queue(&thread_id, queued).await
                            } else {
                                session.send_queued_now(&thread_id, queued, target).await
                            }
                        })
                    }
                    Service::Remote(remote) => {
                        let remote = remote.clone();
                        Task::future(async move {
                            if resume {
                                remote.resume_queue(&thread_id, queued).await
                            } else {
                                remote.send_queued_now(&thread_id, queued, target).await
                            }
                        })
                    }
                };
                return Action::Task(
                    send.map(|result| Message::QueuedSent(result.map_err(|e| e.to_string()))),
                );
            }
            Message::QueuedSent(result) => {
                self.sending_queued = false;
                if let Err(error) = result {
                    return Action::error(i18n::composer().send_failed, error);
                }
            }
            Message::Stop(run) => {
                return context.map_or(Action::None, |context| self.stop(context, run));
            }
            Message::Sent {
                target,
                prompt,
                result,
            } => return self.sent(target, &prompt, result),
            Message::Stopped {
                target,
                run,
                result: Err(error),
            } => {
                if let Some(draft) = self.drafts.get_mut(&target)
                    && draft.stopping == Some(run)
                {
                    draft.stopping = None;
                    return Action::error(i18n::composer().stop_failed, error);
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
        if draft.sending || draft.choosing || draft.attachment_count() >= MAX_ATTACHMENTS {
            return Action::None;
        }
        draft.choosing = true;
        let directory = directory.map(Path::to_owned);
        let title = i18n::composer().attach_files;
        Action::Task(Task::perform(
            ice_desktop_platform::blocking(move || {
                let mut dialog = rfd::FileDialog::new().set_title(title);
                if let Some(directory) = directory {
                    dialog = dialog.set_directory(directory);
                }
                Ok(dialog
                    .pick_files()
                    .unwrap_or_default()
                    .into_iter()
                    .map(DraftFile::Selected)
                    .collect())
            }),
            move |files| Message::Picked { target, files },
        ))
    }

    fn sent(&mut self, target: Target, prompt: &str, result: Result<String, String>) -> Action {
        let Some(draft) = self.drafts.get_mut(&target) else {
            return Action::None;
        };
        draft.sending = false;
        let confirmed = draft.pending.as_ref().filter(|pending| pending.confirmed);
        let thread = match result {
            Ok(thread) => thread,
            Err(_) if let Some(pending) = confirmed => pending.preview.thread.clone(),
            Err(error) => {
                if let Some(mut pending) = draft.pending.take() {
                    pending.references.append(&mut draft.references);
                    draft.references = pending.references;
                    draft.text.restore(pending.original);
                    pending.preview.files.append(&mut draft.files);
                    draft.files = pending.preview.files;
                }
                return Action::error(i18n::composer().send_failed, error);
            }
        };
        if let Some(pending) = &mut draft.pending {
            pending.preview.thread.clone_from(&thread);
            if pending.confirmed {
                draft.pending = None;
            }
        } else {
            draft.files.clear();
            if prompt_context::compose(draft.text.prompt().trim(), &draft.references) == prompt {
                draft.text = Default::default();
                draft.references.clear();
            }
        }
        draft.fresh_context = false;
        draft.command_notice = None;
        draft.workspace_strategy = None;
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
            self.prune_thumbnails();
            Action::Sent(thread)
        } else {
            self.prune_thumbnails();
            Action::None
        }
    }

    fn send(&mut self, context: Context<'_>, alternate: bool) -> Action {
        let Some(target) = self.active.clone() else {
            return Action::None;
        };
        let Some(draft) = self.drafts.get_mut(&target) else {
            return Action::None;
        };
        if !draft.references.iter().all(Reference::fits_wire) {
            return Action::warning(i18n::composer().reference_long);
        }
        let raw = draft.text.prompt();
        let raw = raw.trim();
        let prompt = prompt_context::compose(raw, &draft.references);
        if draft.sending
            || draft.queue_edit.is_some()
            || draft.pending.is_some()
            || draft.compact_request.is_some()
            || draft.choosing
            || (prompt.is_empty() && draft.files.is_empty())
        {
            return Action::None;
        }
        let (command, argument) = raw.split_once(char::is_whitespace).unwrap_or((raw, ""));
        if context.side_chat && matches!(command.to_ascii_lowercase().as_str(), "/side" | "/btw") {
            let prompt = prompt_context::compose(argument.trim(), &draft.references);
            draft.text = Default::default();
            draft.references.clear();
            let files = std::mem::take(&mut draft.files);
            self.suggestions = None;
            return Action::SideChat { prompt, files };
        }
        if draft.files.is_empty() && draft.references.is_empty() {
            match command.to_ascii_lowercase().as_str() {
                "/usage-limits"
                    if argument.is_empty()
                        && let Some(limits) = context.usage_limits(draft) =>
                {
                    draft.command_notice = Some(limits);
                    draft.text = Default::default();
                    self.suggestions = None;
                    return Action::Task(self.focus());
                }
                "/feedback"
                    if context
                        .picker()
                        .and_then(|picker| draft.selection.request(picker))
                        .and_then(|(model, _)| context.catalog?.get(&model.instance_id))
                        .is_some_and(|provider| {
                            provider.driver == ice::provider::ProviderDriver::Codex
                        }) =>
                {
                    let Some(thread) = context.thread.filter(|t| {
                        t.native_id.is_some()
                            && context
                                .catalog
                                .and_then(|c| c.get(&t.model.instance_id))
                                .is_some_and(|p| p.driver == ice::provider::ProviderDriver::Codex)
                    }) else {
                        return Action::warning(i18n::composer().feedback_needs_message);
                    };
                    let id = thread.id.clone();
                    let reason = (!argument.trim().is_empty()).then(|| argument.trim().to_owned());
                    draft.sending = true;
                    let task = match context.service {
                        Service::Local(session) => {
                            let session = session.to_owned_service();
                            Task::future(async move {
                                session.upload_feedback(&id, reason.as_deref()).await
                            })
                        }
                        Service::Remote(remote) => {
                            let remote = remote.clone();
                            Task::future(async move {
                                let mut payload = serde_json::json!({"threadId":id});
                                if let Some(reason) = reason {
                                    payload["reason"] = serde_json::json!(reason);
                                }
                                let value =
                                    remote.request("provider.uploadFeedback", payload).await?;
                                value["feedbackId"]
                                    .as_str()
                                    .map(str::to_owned)
                                    .ok_or_else(|| {
                                        std::io::Error::other("Remote server omitted feedback ID")
                                    })
                            })
                        }
                    };
                    return Action::Task(task.map(move |r| {
                        Message::FeedbackResult(
                            target.clone(),
                            prompt.clone(),
                            r.map_err(|e| e.to_string()),
                        )
                    }));
                }
                "/clear"
                    if argument.is_empty()
                        && context.thread.is_some_and(|t| {
                            t.runs
                                .last()
                                .is_some_and(|r| r.approvals.is_empty() && r.questions.is_empty())
                        }) =>
                {
                    draft.fresh_context = true;
                    draft.text = Default::default();
                    self.suggestions = None;
                    return Action::Task(self.focus());
                }
                "/model" if argument.is_empty() => {
                    draft.text = Default::default();
                    self.suggestions = None;
                    return self.update(
                        Message::ModelPicker(model_picker::Message::Toggle),
                        Some(context),
                    );
                }
                _ => {}
            }
        }
        let ct = i18n::composer();
        let Some(picker) = context.picker() else {
            if let Some(provider) = draft.selection.unavailable_provider(&context)
                && let Some(error) = provider
                    .error
                    .as_deref()
                    .filter(|text| !text.trim().is_empty())
            {
                return Action::error(
                    ct.provider_models_unavailable,
                    format!("{} · {error}", provider.display_name),
                );
            }
            return Action::warning(ct.provider_models_unavailable);
        };
        if let Some(error) = draft.selection.permission_error(picker) {
            return Action::warning(error);
        }
        let Some((model, options)) = draft.selection.request(picker) else {
            return Action::warning(ct.provider_models_unavailable);
        };
        draft.sending = true;
        let title_model = context.title_model.map(str::to_owned);
        let request = MessageTarget {
            project_id: target.project.clone(),
            thread_id: target.thread.clone(),
            draft_id: draft.id.clone(),
            workspace_strategy: draft.workspace_strategy.clone().or_else(|| {
                (target.thread.is_none()
                    && matches!(context.service, Service::Remote(_))
                    && context.defaults.worktree_by_default())
                .then(|| ice::client::WorkspaceStrategy::worktree("HEAD".into(), None))
            }),
        };
        let files = draft.files.clone();
        let active = active_run(context.thread);
        let dispatch = active.map_or(DispatchMode::StartImmediately, |run| {
            let can_steer =
                draft.can_steer(run, Some((&model, &options)), context.catalog, &prompt);
            match context.follow_up_behavior.resolve(can_steer, alternate) {
                FollowUpBehavior::Steer => DispatchMode::SteerActive {
                    target_run_id: run.id,
                },
                FollowUpBehavior::Queue => DispatchMode::QueueAfterActive,
            }
        });
        let fresh_context = draft.fresh_context;
        let message = OutgoingMessage::new(prompt.clone(), options);
        let pending_thread = if matches!(dispatch, DispatchMode::StartImmediately) {
            target.thread.as_ref().or(draft.id.as_ref()).cloned()
        } else {
            None
        };
        if let Some(thread) = &pending_thread {
            draft.pending = Some(PendingSubmission {
                references: std::mem::take(&mut draft.references),
                preview: PendingMessage {
                    thread: thread.clone(),
                    id: message.id.to_string(),
                    key: message.id,
                    document: Default::default(),
                    prompt: prompt.clone(),
                    time: timestamp(),
                    files: std::mem::take(&mut draft.files),
                },
                original: std::mem::take(&mut draft.text),
                confirmed: false,
            });
            self.suggestions = None;
        }
        let send = match context.service {
            Service::Local(session)
                if (active.is_some() || fresh_context)
                    && let Some(thread_id) = target.thread.clone() =>
            {
                let session = session.to_owned_service();
                Task::future(async move {
                    let paths = files.iter().map(|file| file.path().to_owned()).collect();
                    let result = session
                        .dispatch_message(thread_id, model, message, paths, dispatch, fresh_context)
                        .await;
                    drop(files);
                    result.map_err(|e| e.to_string())
                })
            }
            Service::Local(session) => {
                let session = session.to_owned_service();
                Task::future(ice_desktop_platform::blocking(move || {
                    let paths = files.iter().map(|file| file.path().to_owned()).collect();
                    session.send_message(request, model, message, title_model, paths)
                }))
            }
            Service::Remote(remote) => {
                let remote = remote.clone();
                let selection =
                    ice::provider::catalog_model_config(picker.catalogs, &model, &message.options);
                Task::future(async move {
                    remote
                        .send(
                            request,
                            selection,
                            message,
                            dispatch,
                            fresh_context,
                            &files
                                .iter()
                                .map(|file| file.path().to_owned())
                                .collect::<Vec<_>>(),
                        )
                        .await
                        .map_err(|e| e.to_string())
                })
            }
        };
        let task = send.map(move |result| Message::Sent {
            target: target.clone(),
            prompt: prompt.clone(),
            result,
        });
        match pending_thread {
            Some(thread) => Action::Submitting(thread, task),
            None => Action::Task(task),
        }
    }

    fn stop(&mut self, context: Context<'_>, expected_run: Uuid) -> Action {
        let Some(target) = self.active.clone() else {
            return Action::None;
        };
        let Some((thread, run)) = context
            .thread
            .and_then(|thread| Some((thread, thread.runs.last()?)))
            .filter(|(thread, run)| {
                target.thread.as_deref() == Some(thread.id.as_str())
                    && run.id == expected_run
                    && run.status.is_active()
            })
        else {
            return Action::None;
        };
        let draft = self.drafts.entry(target.clone()).or_default();
        if draft.is_stopping(run) {
            return Action::None;
        }
        draft.stopping = Some(run.id);
        let (thread, run) = (thread.id.clone(), run.id);
        let stop = match context.service {
            Service::Local(session) => {
                let session = session.to_owned_service();
                Task::future(ice_desktop_platform::blocking(move || {
                    session.interrupt(&thread, run)
                }))
            }
            Service::Remote(remote) => {
                let remote = remote.clone();
                Task::future(async move {
                    remote
                        .interrupt(thread, run)
                        .await
                        .map_err(|e| e.to_string())
                })
            }
        };
        Action::Task(stop.map(move |result| Message::Stopped {
            target: target.clone(),
            run,
            result,
        }))
    }

    pub fn sync(&mut self, thread: Option<&Thread>, workspace: &Workspace) {
        for (target, draft) in &mut self.drafts {
            if let Some(request) = draft.compact_request
                && let Some(thread) = target
                    .thread
                    .as_ref()
                    .and_then(|id| workspace.threads.get(id))
            {
                let id = request.to_string();
                if thread
                    .local_runs()
                    .iter()
                    .rev()
                    .any(|run| run.message_id == id)
                {
                    draft.compact_request = None;
                }
            }
            if let Some(pending) = &mut draft.pending
                && workspace
                    .threads
                    .get(&pending.preview.thread)
                    .is_some_and(|thread| {
                        thread
                            .runs
                            .iter()
                            .rev()
                            .any(|run| run.message_id == pending.preview.id)
                    })
            {
                pending.confirmed = true;
                if !draft.sending {
                    draft.pending = None;
                }
            }
        }
        if !workspace.projects.is_empty() {
            let active = self.active.as_ref();
            self.drafts.retain(|target, draft| {
                let known = target
                    .thread
                    .as_ref()
                    .is_none_or(|id| workspace.threads.contains_key(id));
                if known {
                    draft.awaiting_thread = false;
                }
                active == Some(target)
                    || draft.sending
                    || draft.choosing
                    || draft.pending.is_some()
                    || (workspace.projects.contains_key(&target.project)
                        && (known || draft.awaiting_thread))
            });
        }
        self.prune_thumbnails();
        self.approvals.sync(thread);
        self.questions.sync(thread);
        if let Some(draft) = self
            .active
            .as_ref()
            .and_then(|target| self.drafts.get_mut(target))
            && draft.stopping != active_run(thread).map(|run| run.id)
        {
            draft.stopping = None;
        }
    }

    fn references_path(&self, path: &Path) -> bool {
        self.drafts
            .values()
            .flat_map(Draft::all_files)
            .chain(self.stash.iter().flat_map(|entry| &entry.files))
            .any(|file| file.path() == path)
    }

    fn prune_thumbnails(&mut self) {
        let live: HashSet<PathBuf> = self
            .drafts
            .values()
            .flat_map(Draft::all_files)
            .chain(self.stash.iter().flat_map(|entry| &entry.files))
            .filter(|file| file.is_image())
            .map(|file| file.path().to_path_buf())
            .collect();
        self.thumbnails.retain(|path, _| live.contains(path));
        self.pending_thumbnails.retain(|path| live.contains(path));
    }
}

fn active_run(thread: Option<&Thread>) -> Option<&Run> {
    thread
        .and_then(|thread| thread.runs.last())
        .filter(|run| run.status.is_active())
}

#[cfg(test)]
mod attachment_tests {
    use super::*;

    #[test]
    fn stashing_preserves_the_next_context_reset_only_in_its_thread() -> Result<(), &'static str> {
        for existing in ["", "draft B"] {
            let mut composer = Composer::default();
            composer.select(Some("project"), Some("a"));
            let draft = composer.edit().ok_or("missing draft A")?;
            draft.files.push(DraftFile::Selected("image.png".into()));
            let _ = composer.update(Message::Stash, None);
            let id = composer.stash.first().ok_or("missing stash")?.id;

            composer.select(Some("project"), Some("b"));
            let draft = composer.edit().ok_or("missing draft B")?;
            draft.fresh_context = true;
            draft.text.append_text(existing.to_owned());
            let _ = composer.update(Message::RestoreStash(id), None);
            assert_eq!(composer.current().files.len(), 1);
            assert!(composer.current().fresh_context);

            let _ = composer.update(Message::Stash, None);
            assert!(composer.current().fresh_context);
            let id = composer.stash.first().ok_or("missing swapped draft")?.id;
            composer.select(Some("project"), Some("a"));
            let _ = composer.update(Message::RestoreStash(id), None);
            assert!(!composer.current().fresh_context);
            composer.select(Some("project"), Some("b"));
            assert!(composer.current().fresh_context);
        }
        Ok(())
    }

    #[tokio::test]
    async fn pasting_first_image_keeps_editor_ready_for_typing()
    -> Result<(), Box<dyn std::error::Error>> {
        use ice_ui::{style::Appearance, test_interface::Interface};
        use iced::{Event, Size, advanced::input_method::Event as Ime, mouse};

        let mut composer = Composer::default();
        composer.select(Some("project"), None);
        let workspace = Workspace::default();
        let bindings = ice_desktop_client::keybindings::Keybindings::default();
        let settings = ViewSettings {
            preferences: Default::default(),
            favorite_models: &[],
            keybindings: &bindings,
        };
        let size = Size::new(500., 280.);
        let mut ui = Interface::new(size).await?;
        let mut frame = |composer: &Composer, input| {
            let view = composer.view(
                None,
                None,
                settings,
                Defaults::new(&workspace, None),
                size,
                Appearance::Light.colors(),
            );
            ui.prepare(view, input)
        };
        let point = frame(&composer, None)
            .0
            .composer_editor
            .ok_or("editor")?
            .center();
        for event in [
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            frame(&composer, Some((Event::Mouse(event), point)));
        }
        let editor = composer.widget_id(view::EDITOR);
        assert!(frame(&composer, None).0.focused.contains(&editor));

        let path = PathBuf::from("pasted.png");
        let picked = Message::Picked {
            target: composer.active.clone().ok_or("target")?,
            files: Ok(vec![DraftFile::Selected(path.clone())]),
        };
        let _ = composer.update(picked, None);
        assert!(frame(&composer, None).0.focused.contains(&editor));
        let _ = composer.update(
            Message::ThumbnailLoaded {
                path,
                result: Ok(ImageHandle::from_rgba(1, 1, vec![255; 4])),
            },
            None,
        );
        let commit = Event::InputMethod(Ime::Commit("继续".into()));
        let (_, messages) = frame(&composer, Some((commit, point)));
        for message in messages {
            let _ = composer.update(message, None);
        }
        assert_eq!(composer.text(), "继续");
        let _ = composer.update(Message::RemoveAttachment(0), None);
        assert!(frame(&composer, None).0.focused.contains(&editor));
        Ok(())
    }

    #[tokio::test]
    async fn wide_draft_image_is_cropped_to_its_square_tile()
    -> Result<(), Box<dyn std::error::Error>> {
        use ice_ui::style::Appearance;
        use iced::{
            Color, Font, Pixels, Rectangle, Renderer, Size,
            advanced::{
                Layout, Renderer as _,
                layout::Limits,
                mouse,
                renderer::{Headless, Style},
                widget::Tree,
            },
        };
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("wide.png");
        let red = image::Rgb([250, 10, 20]);
        image::RgbImage::from_pixel(400, 50, red).save(&path)?;
        let mut composer = Composer::default();
        composer.select(Some("project"), None);
        composer
            .edit()
            .ok_or("missing draft")?
            .files
            .push(DraftFile::Selected(path));
        let workspace = Workspace::default();
        let bindings = ice_desktop_client::keybindings::Keybindings::default();
        let settings = ViewSettings {
            preferences: Default::default(),
            favorite_models: &[],
            keybindings: &bindings,
        };
        let size = Size::new(500.0, 220.0);
        let mut view = composer.view(
            None,
            None,
            settings,
            Defaults::new(&workspace, None),
            size,
            Appearance::Light.colors(),
        );
        let mut renderer =
            <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
                .await
                .ok_or("missing renderer")?;
        let mut tree = Tree::new(&view);
        let widget = view.as_widget_mut();
        let node = widget.layout(&mut tree, &renderer, &Limits::new(Size::ZERO, size));
        let viewport = Rectangle::with_size(size);
        renderer.reset(viewport);
        widget.draw(
            &tree,
            &mut renderer,
            &Appearance::Light.theme(),
            &Style::default(),
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &viewport,
        );
        let pixels = renderer.screenshot(Size::new(500, 220), 1.0, Color::WHITE);
        let frame = image::RgbaImage::from_raw(500, 220, pixels).ok_or("invalid screenshot")?;
        // Across the middle of the first attachment, the visible colored run must
        // equal one tile, regardless of the aspect ratio of the underlying image.
        let red_width = frame
            .rows()
            .map(|row| row.filter(|pixel| pixel.0[..3] == red.0).count())
            .max()
            .ok_or("empty screenshot")?;
        let tile = (settings.preferences.typography.input_size() * 5.0).clamp(48.0, 80.0);
        assert!(
            (red_width as f32 - tile).abs() <= 1.0,
            "painted {red_width} px across a {tile} px tile"
        );
        Ok(())
    }

    #[test]
    fn preview_and_remove_use_the_clicked_attachment_in_a_mixed_draft() -> Result<(), &'static str>
    {
        let mut composer = Composer::default();
        composer.select(Some("project"), None);
        let draft = composer.edit().ok_or("missing draft")?;
        draft.files = ["first.png", "notes.txt", "second.png"]
            .map(|path| DraftFile::Selected(path.into()))
            .into();
        assert!(matches!(
            composer.update(Message::PreviewImage(1), None),
            Action::None
        ));
        let Action::Preview(selection) = composer.update(Message::PreviewImage(2), None) else {
            return Err("missing gallery");
        };
        assert_eq!(selection.items.len(), 2);
        assert_eq!(
            selection.current().ok_or("missing image")?.name,
            "second.png"
        );
        assert_eq!(composer.current().files.len(), 3);
        let _ = composer.update(Message::RemoveAttachment(0), None);
        let Action::Preview(selection) = composer.update(Message::PreviewImage(1), None) else {
            return Err("missing remaining image");
        };
        assert_eq!(selection.index, 0);
        assert_eq!(selection.items.len(), 1);
        assert_eq!(
            selection.current().ok_or("missing image")?.name,
            "second.png"
        );
        Ok(())
    }
}

#[cfg(test)]
mod file_menu_tests {
    use super::*;
    #[test]
    fn append_after_a_selected_multiline_draft() -> Result<(), &'static str> {
        let mut composer = Composer::default();
        composer.select(Some("project"), Some("first"));
        let draft = composer.edit().ok_or("draft")?;
        draft
            .text
            .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
                std::sync::Arc::new("首行\n光标".into()),
            )));
        draft.text.perform(text_editor::Action::SelectAll);
        let _ = composer.append_file("src/中 文.rs".into());
        assert_eq!(
            composer.current().text.prompt(),
            format!("首行\n光标 {} ", file_mention("src/中 文.rs".into()))
        );
        composer.select(Some("project"), Some("second"));
        assert!(composer.current().text.prompt().is_empty());
        Ok(())
    }
}

#[cfg(feature = "test-support")]
impl Composer {
    pub fn active_target(&self) -> Option<Target> {
        self.active.clone()
    }
    pub fn pending_confirmed(&self) -> bool {
        self.current()
            .pending
            .as_ref()
            .is_some_and(|pending| pending.confirmed)
    }
    pub fn draft_prompt(&self) -> String {
        self.current().text.prompt()
    }
    pub fn draft_files(&self) -> &[DraftFile] {
        &self.current().files
    }
    pub fn attach_for_test(&mut self, file: DraftFile) -> Result<(), &'static str> {
        self.edit().ok_or("draft")?.files.push(file);
        Ok(())
    }
}
