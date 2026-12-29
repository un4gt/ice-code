use std::{collections::HashMap, path::Path};

use ice::orchestration::{ModelSelection, Thread, Workspace};
use ice_code_server::local::Session;
use ice_ui::{
    button::{Size as UiButtonSize, Variant, button},
    tooltip::tooltip,
};
use iced::{
    Center, Element, Fill, Padding, Size, Task,
    widget::{Space, column, container, row, text},
};
use shadcn_iced::{button::Size as ShadcnButtonSize, dialog::dialog, icon::lucide};

use super::super::{
    composer::{self, Composer, DraftFile},
    gallery, sidebar,
    transcript::{self, Conversation, ForkButton, MessageColumn, Transcript, media::ImageState},
};
use crate::app::{
    backend::Backend,
    i18n,
    settings::{Preferences, Settings},
    style::{self, ButtonStyle, Colors},
};

const HEADER_HEIGHT: f32 = 36.0;
const CONTENT_INSET: f32 = 12.0;

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Transcript(String, transcript::Message),
    Composer(String, composer::Message),
    AddToChat(String),
    RequestDelete(String),
    ConfirmDelete(String),
    CancelDelete(String),
    Deleted(String, Result<(), String>),
    Close(String),
}

pub(super) enum Action {
    None,
    Task(Task<Message>),
    Notify(composer::Notice, Task<Message>),
    AddToChat(String),
    Close(String),
    Deleted(String),
    ToggleFavorite(ModelSelection),
    Preview(Option<String>, gallery::Selection),
    Transcript(transcript::Message),
}

struct Pane {
    transcript: Transcript,
    composer: Composer,
    confirm_delete: bool,
    deleting: bool,
    error: Option<String>,
}

impl Pane {
    fn new(thread_id: &str) -> Self {
        Self {
            transcript: Transcript::default(),
            composer: Composer::with_id_prefix(format!("side-chat-{thread_id}")),
            confirm_delete: false,
            deleting: false,
            error: None,
        }
    }
}

#[derive(Default)]
pub(super) struct Panel {
    panes: HashMap<String, Pane>,
}

impl Panel {
    pub(super) fn is_animating(&self) -> bool {
        self.panes
            .values()
            .any(|pane| pane.transcript.is_animating() || pane.composer.is_animating())
    }

    pub(super) fn advance_motion(&mut self, dt: f32) {
        for pane in self.panes.values_mut() {
            pane.transcript.advance_motion(dt);
            pane.composer.advance_motion(dt);
        }
    }

    pub(super) fn set_modifiers(&mut self, command: bool) {
        for pane in self.panes.values_mut() {
            pane.composer.command_modifier = command;
        }
    }

    pub(super) fn close_pickers(&mut self) {
        for pane in self.panes.values_mut() {
            pane.composer.close_picker();
        }
    }

    pub(super) fn dismiss(&mut self, active_id: &str) -> bool {
        let Some(pane) = self.panes.get_mut(active_id) else {
            return false;
        };
        if pane.confirm_delete {
            pane.confirm_delete = false;
            return true;
        }
        if pane.composer.picker_open() {
            pane.composer.close_picker();
            return true;
        }
        pane.transcript.dismiss()
    }

    pub(super) fn remove(&mut self, thread_id: &str) {
        self.panes.remove(thread_id);
    }

    pub(super) fn clear(&mut self) {
        self.panes.clear();
    }

    pub(super) fn insert_thread(
        &mut self,
        id: &str,
        environment: &ice::environment::EnvironmentIdentity,
        thread: &Thread,
    ) -> Task<Message> {
        let Some(pane) = self.panes.get_mut(id) else {
            return Task::none();
        };
        let id = id.to_owned();
        pane.composer
            .insert_thread(environment, thread)
            .map(move |msg| Message::Composer(id.clone(), msg))
    }

    pub(super) fn image(&self, thread_id: &str, source: &str) -> Option<&ImageState> {
        self.panes.get(thread_id)?.transcript.images.get(source)
    }

    pub(super) fn load_image(
        &mut self,
        thread_id: &str,
        source: &str,
        retry: bool,
    ) -> Task<Message> {
        let Some(pane) = self.panes.get_mut(thread_id) else {
            return Task::none();
        };
        let id = thread_id.to_owned();
        pane.transcript
            .images
            .load(source, retry)
            .map(move |message| Message::Transcript(id.clone(), message))
    }

    pub(super) fn sync(
        &mut self,
        open_ids: &[&str],
        project_id: &str,
        session: Option<&Session>,
        workspace: &Workspace,
    ) -> Task<Message> {
        self.panes.retain(|id, _| open_ids.contains(&id.as_str()));
        let mut tasks = Vec::new();
        for &id in open_ids {
            let pane = self
                .panes
                .entry(id.to_owned())
                .or_insert_with(|| Pane::new(id));
            let thread = workspace.threads.get(id).map(std::sync::Arc::as_ref);
            pane.composer.select(Some(project_id), Some(id));
            pane.composer.sync(thread, workspace);
            let directory = side_chat_directory(workspace, project_id, thread);
            let thread_id = id.to_owned();
            tasks.push(
                pane.transcript
                    .sync(
                        thread,
                        directory,
                        session.map(|session| session.thread_storage(thread)),
                    )
                    .map(move |message| Message::Transcript(thread_id.clone(), message)),
            );
        }
        Task::batch(tasks)
    }

    pub(super) fn open(
        &mut self,
        thread_id: &str,
        project_id: &str,
        session: Option<&Session>,
        workspace: &Workspace,
    ) -> Task<Message> {
        let pane = self
            .panes
            .entry(thread_id.to_owned())
            .or_insert_with(|| Pane::new(thread_id));
        let thread = workspace.threads.get(thread_id).map(std::sync::Arc::as_ref);
        pane.composer.select(Some(project_id), Some(thread_id));
        pane.composer.sync(thread, workspace);
        let directory = side_chat_directory(workspace, project_id, thread);
        let id_sync = thread_id.to_owned();
        let id_resume = thread_id.to_owned();
        let id_focus = thread_id.to_owned();
        Task::batch([
            pane.transcript
                .sync(
                    thread,
                    directory,
                    session.map(|session| session.thread_storage(thread)),
                )
                .map(move |message| Message::Transcript(id_sync.clone(), message)),
            pane.transcript
                .resume()
                .map(move |message| Message::Transcript(id_resume.clone(), message)),
            pane.composer
                .focus()
                .map(move |message| Message::Composer(id_focus.clone(), message)),
        ])
    }

    pub(super) fn start_with_prompt(
        &mut self,
        thread_id: &str,
        project_id: &str,
        prompt: String,
        files: Vec<DraftFile>,
        backend: &Backend,
        settings: &Settings,
    ) -> Action {
        let pane = self
            .panes
            .entry(thread_id.to_owned())
            .or_insert_with(|| Pane::new(thread_id));
        let thread = backend
            .workspace
            .threads
            .get(thread_id)
            .map(std::sync::Arc::as_ref);
        pane.composer.select(Some(project_id), Some(thread_id));
        pane.composer.sync(thread, &backend.workspace);
        let directory = side_chat_directory(&backend.workspace, project_id, thread);
        let sync_id = thread_id.to_owned();
        let sync_task = pane
            .transcript
            .sync(
                thread,
                directory,
                backend
                    .session
                    .as_ref()
                    .map(|session| session.thread_storage(thread)),
            )
            .map(move |message| Message::Transcript(sync_id.clone(), message));
        let focus_id = thread_id.to_owned();
        let focus_task = pane
            .composer
            .focus()
            .map(move |message| Message::Composer(focus_id.clone(), message));
        let context = build_composer_context(project_id, thread, backend, settings);
        let send_action = pane.composer.seed_and_send(prompt, files, context);
        let mut tasks = vec![sync_task, focus_task];
        match send_action {
            composer::Action::None | composer::Action::Sent(_) => Action::Task(Task::batch(tasks)),
            composer::Action::Notify(notice, task) => {
                let id = thread_id.to_owned();
                tasks.push(task.map(move |message| Message::Composer(id.clone(), message)));
                Action::Notify(notice, Task::batch(tasks))
            }
            composer::Action::Task(task) => {
                let id = thread_id.to_owned();
                tasks.push(task.map(move |message| Message::Composer(id.clone(), message)));
                Action::Task(Task::batch(tasks))
            }
            composer::Action::Submitting(target_thread, task) => {
                let follow_id = thread_id.to_owned();
                let comp_id = thread_id.to_owned();
                tasks.push(
                    pane.transcript
                        .follow_latest(&target_thread)
                        .map(move |message| Message::Transcript(follow_id.clone(), message)),
                );
                tasks.push(task.map(move |message| Message::Composer(comp_id.clone(), message)));
                Action::Task(Task::batch(tasks))
            }
            composer::Action::Preview(selection) => Action::Preview(None, selection),
            composer::Action::ToggleFavorite(model) => Action::ToggleFavorite(model),
            composer::Action::SideChat { .. } => Action::Task(Task::batch(tasks)),
        }
    }

    pub(super) fn update(
        &mut self,
        message: Message,
        project_id: &str,
        backend: &Backend,
        settings: &Settings,
    ) -> Action {
        match message {
            Message::Transcript(id, msg) => match msg {
                transcript::Message::Quote(quote) => {
                    let (Some(pane), Some(env)) = (self.panes.get_mut(&id), backend.environment())
                    else {
                        return Action::None;
                    };
                    let mut quote = std::sync::Arc::unwrap_or_clone(quote);
                    quote.environment = env.id.to_string();
                    Action::Task(
                        pane.composer
                            .cite(quote)
                            .map(move |msg| Message::Composer(id.clone(), msg)),
                    )
                }
                transcript::Message::OpenLink(ref link)
                    if let Some(quote) = ice::prompt_context::Citation::parse(link)
                        && quote.thread == id
                        && backend
                            .environment()
                            .is_some_and(|env| env.id.to_string() == quote.environment) =>
                {
                    self.update(
                        Message::Transcript(id, transcript::Message::JumpQuote(quote.into())),
                        project_id,
                        backend,
                        settings,
                    )
                }
                transcript::Message::Inspect(selection) => Action::Preview(Some(id), selection),
                transcript::Message::OpenLink(_)
                | transcript::Message::OpenExternalLink(_)
                | transcript::Message::OpenThread(_)
                | transcript::Message::TableCopyFailed(_)
                | transcript::Message::OpenFileInEditor(_)
                | transcript::Message::OpenInBrowser { .. }
                | transcript::Message::RevealFile(_)
                | transcript::Message::Html(_)
                | transcript::Message::OpenVisualization(_) => Action::Transcript(msg),
                other => {
                    let Some(pane) = self.panes.get_mut(&id) else {
                        return Action::None;
                    };
                    let thread = backend
                        .workspace
                        .threads
                        .get(&id)
                        .map(std::sync::Arc::as_ref);
                    let map_id = id.clone();
                    Action::Task(
                        pane.transcript
                            .update(
                                other,
                                thread,
                                backend.session.as_ref().map(Session::attachment_storage),
                            )
                            .map(move |message| Message::Transcript(map_id.clone(), message)),
                    )
                }
            },
            Message::Composer(id, composer::Message::OpenCitation(link)) => self.update(
                Message::Transcript(id, transcript::Message::OpenLink(link)),
                project_id,
                backend,
                settings,
            ),
            Message::Composer(id, msg) => {
                let pane = self
                    .panes
                    .entry(id.clone())
                    .or_insert_with(|| Pane::new(&id));
                pane.composer.select(Some(project_id), Some(&id));
                let thread = backend
                    .workspace
                    .threads
                    .get(&id)
                    .map(std::sync::Arc::as_ref);
                let context = build_composer_context(project_id, thread, backend, settings);
                match pane.composer.update(msg, context) {
                    composer::Action::None | composer::Action::Sent(_) => Action::None,
                    composer::Action::Notify(notice, task) => Action::Notify(
                        notice,
                        task.map(move |message| Message::Composer(id.clone(), message)),
                    ),
                    composer::Action::Task(task) => {
                        let map_id = id.clone();
                        Action::Task(
                            task.map(move |message| Message::Composer(map_id.clone(), message)),
                        )
                    }
                    composer::Action::Submitting(target_thread, task) => {
                        let follow_id = id.clone();
                        let comp_id = id.clone();
                        Action::Task(Task::batch([
                            pane.transcript
                                .follow_latest(&target_thread)
                                .map(move |message| {
                                    Message::Transcript(follow_id.clone(), message)
                                }),
                            task.map(move |message| Message::Composer(comp_id.clone(), message)),
                        ]))
                    }
                    composer::Action::Preview(selection) => Action::Preview(None, selection),
                    composer::Action::ToggleFavorite(model) => Action::ToggleFavorite(model),
                    composer::Action::SideChat { .. } => Action::None,
                }
            }
            Message::AddToChat(id) => Action::AddToChat(id),
            Message::Close(id) => Action::Close(id),
            Message::RequestDelete(id) => {
                let pane = self
                    .panes
                    .entry(id.clone())
                    .or_insert_with(|| Pane::new(&id));
                if pane.deleting {
                    return Action::None;
                }
                let used = backend
                    .workspace
                    .threads
                    .get(&id)
                    .is_some_and(|thread| thread.has_side_chat_usage());
                if settings.preferences.confirm_delete && used {
                    pane.confirm_delete = true;
                    return Action::None;
                }
                self.delete_now(id, backend.session.as_ref())
            }
            Message::ConfirmDelete(id) => {
                if let Some(pane) = self.panes.get_mut(&id) {
                    pane.confirm_delete = false;
                }
                self.delete_now(id, backend.session.as_ref())
            }
            Message::CancelDelete(id) => {
                if let Some(pane) = self.panes.get_mut(&id) {
                    pane.confirm_delete = false;
                }
                Action::None
            }
            Message::Deleted(id, result) => match result {
                Ok(()) => {
                    self.panes.remove(&id);
                    Action::Deleted(id)
                }
                Err(error) => {
                    if let Some(pane) = self.panes.get_mut(&id) {
                        pane.deleting = false;
                        pane.error = Some(error);
                    }
                    Action::None
                }
            },
        }
    }

    fn delete_now(&mut self, id: String, session: Option<&Session>) -> Action {
        let Some(session) = session.cloned() else {
            return Action::None;
        };
        let pane = self
            .panes
            .entry(id.clone())
            .or_insert_with(|| Pane::new(&id));
        if pane.deleting {
            return Action::None;
        }
        pane.deleting = true;
        pane.error = None;
        let thread_id = id.clone();
        Action::Task(Task::perform(
            async move {
                session
                    .delete_thread(&thread_id)
                    .await
                    .map_err(|error| error.to_string())
            },
            move |result| Message::Deleted(id, result),
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn view<'a>(
        &'a self,
        thread_id: &'a str,
        project_id: &'a str,
        backend: &'a Backend,
        settings: &'a Settings,
        preferences: Preferences,
        panel_width: f32,
        viewport: Size,
        cs: Colors,
    ) -> Element<'a, Message> {
        let locale = i18n::current();
        let pt = locale.panels();
        let Some(thread) = backend
            .workspace
            .threads
            .get(thread_id)
            .map(std::sync::Arc::as_ref)
        else {
            return container(
                column![
                    style::ui_text(pt.side_chat_deleted)
                        .size(style::text_sm())
                        .color(cs.muted),
                    style::control(pt.side_chat_close, ButtonStyle::Quiet)
                        .size(ShadcnButtonSize::Xs)
                        .on_press(Message::Close(thread_id.to_owned())),
                ]
                .spacing(10)
                .align_x(Center),
            )
            .padding(16)
            .center(Fill)
            .into();
        };
        let pane = self.panes.get(thread_id);
        let can_add = thread.has_side_chat_usage();
        let deleting = pane.is_some_and(|pane| pane.deleting);
        let title = if thread.title.trim().is_empty() {
            pt.surface_side_chat
        } else {
            thread.title.as_str()
        };
        let add_button = tooltip(
            style::control_with(
                row![
                    lucide::CORNER_DOWN_LEFT.sized(12).color(if can_add {
                        cs.text
                    } else {
                        cs.muted
                    }),
                    style::ui_text(pt.add_to_chat)
                        .size(style::text_xs())
                        .color(if can_add { cs.text } else { cs.muted }),
                ]
                .spacing(5)
                .align_y(Center),
                ButtonStyle::Quiet,
            )
            .size(ShadcnButtonSize::Xs)
            .padding_x(8.0)
            .disabled(!can_add)
            .on_press_maybe(can_add.then(|| Message::AddToChat(thread_id.to_owned()))),
            if can_add {
                pt.side_chat_add_to_chat_tip
            } else {
                pt.side_chat_add_to_chat_disabled
            },
        );
        let delete_button = tooltip(
            style::icon_control(
                lucide::TRASH_2,
                ButtonStyle::Quiet,
                (!deleting).then(|| Message::RequestDelete(thread_id.to_owned())),
            ),
            pt.side_chat_delete,
        );
        let close_button = tooltip(
            style::icon_control(
                lucide::X,
                ButtonStyle::Quiet,
                Some(Message::Close(thread_id.to_owned())),
            ),
            pt.side_chat_close,
        );
        let header = container(
            row![
                container(
                    style::ui_text(sidebar::short(title, 48))
                        .size(style::text_sm())
                        .font(style::ui_font_medium())
                        .color(cs.text)
                        .wrapping(text::Wrapping::None),
                )
                .width(Fill)
                .clip(true),
                row![add_button, delete_button, close_button]
                    .spacing(2)
                    .align_y(Center),
            ]
            .spacing(8)
            .align_y(Center)
            .width(Fill)
            .height(Fill),
        )
        .height(HEADER_HEIGHT)
        .padding([0, 10])
        .width(Fill);

        let col_width = (panel_width - CONTENT_INSET * 2.0).max(200.0);
        let mut body = column![header, style::hairline_h(cs.border_subtle, 0.0)]
            .width(Fill)
            .height(Fill);

        if let Some(error) = pane.and_then(|pane| pane.error.as_deref()) {
            body = body.push(
                container(
                    style::ui_text(error)
                        .size(style::text_xs())
                        .color(cs.danger),
                )
                .padding([6, 12])
                .width(Fill),
            );
        }

        if let Some(pane) = pane {
            let directory = side_chat_directory(&backend.workspace, project_id, Some(thread));
            let transcript_id = thread_id.to_owned();
            let transcript = pane
                .transcript
                .view(
                    Conversation {
                        workspace: &backend.workspace,
                        providers: backend.providers.as_ref(),
                        thread: Some(thread),
                        pending: pane.composer.pending(),
                        citation: pane.composer.citation_source(),
                        cached_skills: pane
                            .composer
                            .cached_skills(Some(thread.model.instance_id.as_str()), directory),
                        side_chat_embedded: true,
                    },
                    backend.session.as_ref().map(Session::attachment_storage),
                    cs,
                    preferences,
                    MessageColumn {
                        left: CONTENT_INSET,
                        width: col_width,
                    },
                    ForkButton::Hidden,
                )
                .map(move |message| Message::Transcript(transcript_id.clone(), message));

            let composer_id = thread_id.to_owned();
            let composer = pane
                .composer
                .view(
                    backend.providers.as_ref(),
                    Some(thread),
                    crate::app::workbench::composer_settings(settings),
                    composer::Defaults::new(&backend.workspace, Some(project_id)),
                    Size::new(col_width.max(220.0), viewport.height),
                    cs,
                )
                .map(move |message| Message::Composer(composer_id.clone(), message));

            body = body
                .push(container(transcript).width(Fill).height(Fill))
                .push(
                    container(composer)
                        .padding(Padding {
                            top: 6.0,
                            right: CONTENT_INSET,
                            bottom: CONTENT_INSET,
                            left: CONTENT_INSET,
                        })
                        .width(Fill),
                );
        } else {
            body = body.push(Space::new().height(Fill));
        }

        let confirming = pane.is_some_and(|pane| pane.confirm_delete);
        let cancel_id = thread_id.to_owned();
        let confirm_id = thread_id.to_owned();
        let overlay = dialog(body, confirming).on_close(Message::CancelDelete(cancel_id.clone()));
        if !confirming {
            return overlay.into();
        }
        let common = locale.common();
        overlay
            .title(pt.side_chat_delete)
            .description(locale.side_chat_delete_confirm(title))
            .footer_buttons(move |fill| {
                let cancel = style::control(common.cancel, ButtonStyle::Plain)
                    .size(UiButtonSize::Sm)
                    .on_press(Message::CancelDelete(cancel_id.clone()));
                let confirm = button(common.delete)
                    .variant(Variant::Destructive)
                    .size(UiButtonSize::Sm)
                    .on_press(Message::ConfirmDelete(confirm_id.clone()));
                if fill {
                    vec![cancel.width(Fill).into(), confirm.width(Fill).into()]
                } else {
                    vec![cancel.into(), confirm.into()]
                }
            })
            .into()
    }
}

fn side_chat_directory<'a>(
    workspace: &'a Workspace,
    project_id: &str,
    thread: Option<&'a Thread>,
) -> Option<&'a Path> {
    thread
        .and_then(|thread| thread.metadata.worktree_path.as_deref())
        .or_else(|| {
            workspace
                .projects
                .get(project_id)
                .map(|project| project.root.as_path())
        })
}

fn build_composer_context<'a>(
    project_id: &str,
    thread: Option<&'a Thread>,
    backend: &'a Backend,
    settings: &'a Settings,
) -> Option<composer::Context<'a>> {
    let service = backend
        .remote
        .as_ref()
        .map(composer::Service::Remote)
        .or_else(|| {
            backend
                .session
                .as_ref()
                .map(|session| composer::Service::Local(session))
        })?;
    let directory = side_chat_directory(&backend.workspace, project_id, thread);
    Some(composer::Context {
        service,
        catalog: backend.providers.as_ref(),
        thread,
        favorites: &settings.favorite_models,
        side_chat: false,
        follow_up_behavior: settings.preferences.follow_up_behavior,
        slash_skills: settings.preferences.show_skills_in_slash_menu,
        title_model: settings.title_model.as_deref(),
        directory,
        defaults: composer::Defaults::new(&backend.workspace, Some(project_id)),
    })
}
