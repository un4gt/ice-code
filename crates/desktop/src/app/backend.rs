use std::{io, path::PathBuf};

use iced::{
    Task,
    futures::{SinkExt, Stream},
    stream,
};
use t3coder_core::orchestration::{RunStatus, Workspace};
use t3coder_server::local::{ProviderCatalogs, Session};

#[derive(Debug)]
pub(super) enum Message {
    Connected(Result<(Session, Box<Workspace>), String>),
    Workspace(Result<Box<Workspace>, String>),
    Providers(ProviderCatalogs),
}

pub(super) enum Action {
    None,
    Connected(Task<Message>),
    WorkspaceChanged(Vec<String>),
}

#[derive(Default)]
pub(super) struct Backend {
    pub session: Option<Session>,
    pub remote: Option<super::settings::providers::remote::Remote>,
    pub workspace: Workspace,
    pub providers: Option<ProviderCatalogs>,
    pub error: Option<String>,
    connecting: bool,
}

impl Backend {
    pub(super) fn connect(&mut self, userdata: PathBuf) -> Task<Message> {
        if self.session.is_some() || self.connecting {
            return Task::none();
        }
        self.error = None;
        self.connecting = true;
        Task::perform(
            blocking(move || {
                let session = Session::open(&userdata)?;
                let workspace = session.snapshot()?;
                Ok((session, Box::new(workspace)))
            }),
            Message::Connected,
        )
    }

    pub(super) fn update(&mut self, message: Message) -> Action {
        match message {
            Message::Connected(Ok((session, workspace))) => {
                self.connecting = false;
                self.session = Some(session.clone());
                self.workspace = *workspace;
                Action::Connected(Task::run(events(session), |message| message))
            }
            Message::Connected(Err(error)) => {
                self.connecting = false;
                self.error = Some(error);
                Action::None
            }
            Message::Workspace(result) => {
                let completed = match result {
                    Ok(workspace) => {
                        let completed = workspace
                            .threads
                            .values()
                            .filter(|thread| {
                                !thread.is_side_chat()
                                    && self
                                        .workspace
                                        .threads
                                        .get(&thread.id)
                                        .and_then(|previous| previous.runs.last())
                                        .zip(thread.runs.last())
                                        .is_some_and(|(before, after)| {
                                            before.id == after.id
                                                && before.status.is_active()
                                                && after.status == RunStatus::Completed
                                        })
                            })
                            .map(|thread| thread.title.clone())
                            .collect();
                        self.error = None;
                        self.workspace = *workspace;
                        completed
                    }
                    Err(error) => {
                        self.error = Some(error);
                        Vec::new()
                    }
                };
                Action::WorkspaceChanged(completed)
            }
            Message::Providers(catalog) => {
                self.providers = Some(catalog);
                Action::None
            }
        }
    }

    pub(super) fn refresh_providers(&self) -> Task<Message> {
        let Some(session) = self.session.clone() else {
            return Task::none();
        };
        Task::future(async move { session.refresh_providers().await }).discard()
    }

    pub(super) fn shutdown(&mut self) -> Task<Message> {
        let Some(session) = self.session.take() else {
            return Task::none();
        };
        Task::future(async move { session.shutdown().await }).discard()
    }
}

fn events(session: Session) -> impl Stream<Item = Message> {
    stream::channel(8, async move |mut output| {
        let mut workspace = session.workspace_changes();
        let mut providers = session.providers();
        let initial = providers.borrow_and_update().clone();
        if output.send(Message::Providers(initial)).await.is_err()
            || output
                .send(Message::Workspace(
                    session
                        .snapshot()
                        .map(Box::new)
                        .map_err(|error| error.to_string()),
                ))
                .await
                .is_err()
        {
            return;
        }
        loop {
            let message = tokio::select! {
                Ok(()) = workspace.changed() => Message::Workspace(session.snapshot().map(Box::new).map_err(|error| error.to_string())),
                Ok(()) = providers.changed() => Message::Providers(providers.borrow_and_update().clone()),
                else => break,
            };
            if output.send(message).await.is_err() {
                break;
            }
        }
    })
}

pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}
