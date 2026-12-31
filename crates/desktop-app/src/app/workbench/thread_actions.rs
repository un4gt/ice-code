use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use ice::client::{ForkPoint, MAX_ATTACHMENTS, RollbackTarget, WorkspaceStrategy};
use ice::orchestration::{Attachment, ThreadMutation};
use ice_code_server::local::Session;
use ice_desktop_platform::DraftFile;
use iced::Task;

use crate::app::{backend, i18n, settings::providers::remote::Remote};

pub(super) enum Destination {
    New(WorkspaceStrategy),
    InPlace(RollbackTarget),
}

#[derive(Clone, Debug)]
pub(in crate::app) struct EditDraft {
    pub project: String,
    pub prompt: String,
    pub files: Vec<DraftFile>,
}

pub(super) async fn prepare_draft(
    project: String,
    prompt: String,
    attachments: Vec<Attachment>,
    session: Option<&Session>,
    remote: Option<&Remote>,
) -> Result<EditDraft, String> {
    if attachments.len() > MAX_ATTACHMENTS {
        return Err(i18n::current().max_attachments_error(MAX_ATTACHMENTS));
    }
    let mut files = Vec::with_capacity(attachments.len());
    for attachment in attachments {
        let name = attachment.name.clone();
        let file = restore_file(attachment, session, remote)
            .await
            .map_err(|error| format!("{name} — {error}"))?;
        files.push(file);
    }
    Ok(EditDraft {
        project,
        prompt,
        files,
    })
}

async fn restore_file(
    attachment: Attachment,
    session: Option<&Session>,
    remote: Option<&Remote>,
) -> Result<DraftFile, String> {
    if let Some(remote) = remote {
        let bytes = remote
            .attachment_bytes(attachment.id)
            .await
            .map_err(|error| error.to_string())?;
        return backend::blocking(move || DraftFile::restore(&attachment, bytes.as_slice())).await;
    }
    let path = session
        .and_then(|session| session.attachment_file(&attachment))
        .ok_or_else(|| i18n::composer().workspace_unavailable.to_owned())?;
    backend::blocking(move || {
        let file = std::fs::File::open(path)?;
        DraftFile::restore(&attachment, file)
    })
    .await
}

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    BranchLoaded {
        request: u64,
        checkout: PathBuf,
        result: Result<Option<String>, String>,
    },
    MutationFinished {
        thread_id: String,
        leave_thread: bool,
        result: Result<(), String>,
    },
    TitleFinished {
        thread_id: String,
        result: Result<(), String>,
    },
    ForkFinished {
        source: String,
        point: ForkPoint,
        result: Result<(String, Option<EditDraft>), String>,
    },
}

pub(super) enum Action {
    Leave(String),
    OpenFork {
        source: String,
        target: String,
        draft: Option<EditDraft>,
    },
    TitleRegenerated,
    Failed {
        title: &'static str,
        detail: String,
    },
}

#[derive(Default)]
pub(super) struct ThreadActions {
    pub(super) branches: BTreeMap<PathBuf, String>,
    pub(super) regenerating: BTreeSet<String>,
    pub(super) forking: BTreeSet<String>,
    branch_request: u64,
}

impl ThreadActions {
    pub(super) fn inspect_branch(
        &mut self,
        state: &backend::Backend,
        project_id: &str,
        thread_id: &str,
    ) -> Task<Message> {
        // A menu only owns the lookups it started. Another client or the
        // agent may have switched HEAD since this same menu was last open.
        self.branch_request += 1;
        self.branches.clear();
        let request = self.branch_request;
        let Some(project) = state.workspace.projects.get(project_id) else {
            return Task::none();
        };
        if let Some(remote) = &state.remote {
            if !remote.allows("filesystem:read") {
                return Task::none();
            }
        } else if state.session.is_none() {
            return Task::none();
        }
        let mut checkouts = vec![project.root.clone()];
        if let Some(thread) = state.workspace.threads.summary(thread_id)
            && thread.project_id == project_id
            && let Some(path) = &thread.metadata.worktree_path
            && path != &project.root
        {
            checkouts.push(path.clone());
        }
        Task::batch(checkouts.into_iter().map(|checkout| {
            let path = checkout.clone();
            let loaded = move |result| Message::BranchLoaded {
                request,
                checkout,
                result,
            };
            if let Some(remote) = state.remote.clone() {
                Task::perform(
                    async move {
                        remote
                            .current_branch(&path)
                            .await
                            .map_err(|error| error.to_string())
                    },
                    loaded,
                )
            } else {
                Task::perform(
                    backend::blocking(move || Ok(ice_workspace::repository::current_branch(&path))),
                    loaded,
                )
            }
        }))
    }

    pub(super) fn mutate(
        &mut self,
        session: &Session,
        thread_id: String,
        mutation: ThreadMutation,
    ) -> Task<Message> {
        let deleting = matches!(&mutation, ThreadMutation::Delete);
        let leave_thread = matches!(
            &mutation,
            ThreadMutation::Delete
                | ThreadMutation::Archive(true)
                | ThreadMutation::Settle
                | ThreadMutation::Snooze(_)
        );
        let session = session.clone();
        let target = thread_id.clone();
        Task::perform(
            async move {
                if deleting {
                    session
                        .delete_thread(&target)
                        .await
                        .map_err(|error| error.to_string())
                } else {
                    backend::blocking(move || session.mutate_thread(&target, mutation)).await
                }
            },
            move |result| Message::MutationFinished {
                thread_id,
                leave_thread,
                result,
            },
        )
    }

    pub(super) fn regenerate(
        &mut self,
        backend: &backend::Backend,
        thread_id: String,
        title_model: Option<String>,
    ) -> Task<Message> {
        if !self.regenerating.insert(thread_id.clone()) {
            return Task::none();
        }
        let session = backend.session.clone();
        let remote = backend.remote.clone();
        let target = thread_id.clone();
        Task::perform(
            async move {
                match (remote, session) {
                    (Some(remote), _) => remote.regenerate_title(target).await,
                    (_, Some(session)) => {
                        session.regenerate_thread_title(&target, title_model).await
                    }
                    _ => Err(std::io::Error::other("Workspace disconnected")),
                }
                .map_err(|error| error.to_string())
            },
            move |result| Message::TitleFinished { thread_id, result },
        )
    }

    pub(super) fn edit_or_fork(
        &mut self,
        backend: &backend::Backend,
        source: String,
        point: ForkPoint,
        destination: Destination,
    ) -> Task<Message> {
        let edit = if let ForkPoint::BeforeRun { run_id } = point {
            let Some(thread) = backend.workspace.threads.get(&source) else {
                return Task::none();
            };
            let Some(run) = thread
                .runs
                .iter()
                .find(|run| run.id == run_id && run.has_editable_prompt())
            else {
                return Task::none();
            };
            Some((
                thread.project_id.clone(),
                run.prompt.clone(),
                run.attachments.clone(),
            ))
        } else {
            None
        };
        if !self.forking.insert(source.clone()) {
            return Task::none();
        }
        let session = backend.session.clone();
        let remote = backend.remote.clone();
        let thread_id = source.clone();
        Task::perform(
            async move {
                // Prepare every attachment before creating either the thread or a checkout.
                let draft = if let Some((project, prompt, attachments)) = edit {
                    Some(
                        prepare_draft(
                            project,
                            prompt,
                            attachments,
                            session.as_ref(),
                            remote.as_ref(),
                        )
                        .await?,
                    )
                } else {
                    None
                };
                let target = match destination {
                    Destination::InPlace(target) => {
                        match (remote, session) {
                            (Some(remote), _) => remote.rollback(&thread_id, target).await,
                            (_, Some(session)) => session.rollback(&thread_id, target).await,
                            _ => Err(std::io::Error::other("Workspace disconnected")),
                        }
                        .map_err(|error| error.to_string())?;
                        thread_id
                    }
                    Destination::New(strategy) => match (remote, session) {
                        (Some(remote), _) => {
                            remote.fork_thread(&thread_id, point, Some(strategy)).await
                        }
                        (_, Some(session)) => {
                            session
                                .fork_thread_in(&thread_id, point, Some(strategy))
                                .await
                        }
                        _ => Err(std::io::Error::other("Workspace disconnected")),
                    }
                    .map_err(|error| error.to_string())?,
                };
                Ok((target, draft))
            },
            move |result| Message::ForkFinished {
                source,
                point,
                result,
            },
        )
    }

    pub(super) fn update(&mut self, message: Message) -> Option<Action> {
        let wt = i18n::workbench();
        match message {
            Message::BranchLoaded {
                request,
                checkout,
                result,
            } => {
                if request == self.branch_request
                    && let Ok(Some(branch)) = result
                {
                    self.branches.insert(checkout, branch);
                }
            }
            Message::MutationFinished {
                thread_id,
                leave_thread,
                result,
            } => match result {
                Ok(()) if leave_thread => return Some(Action::Leave(thread_id)),
                Err(detail) => {
                    return Some(Action::Failed {
                        title: wt.thread_action_failed,
                        detail,
                    });
                }
                _ => {}
            },
            Message::TitleFinished { thread_id, result } => {
                self.regenerating.remove(&thread_id);
                return Some(match result {
                    Ok(()) => Action::TitleRegenerated,
                    Err(detail) => Action::Failed {
                        title: wt.could_not_regenerate_title,
                        detail,
                    },
                });
            }
            Message::ForkFinished {
                source,
                point,
                result,
            } => {
                self.forking.remove(&source);
                return Some(match result {
                    Ok((target, draft)) => Action::OpenFork {
                        source,
                        target,
                        draft,
                    },
                    Err(detail) => Action::Failed {
                        title: if matches!(point, ForkPoint::BeforeRun { .. }) {
                            wt.edit_failed
                        } else {
                            wt.could_not_fork_response
                        },
                        detail,
                    },
                });
            }
        }
        None
    }
}
