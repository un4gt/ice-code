use std::{io, path::PathBuf};

use iced::{
    Task,
    futures::{SinkExt, Stream},
    stream,
};
use t3coder_core::orchestration::Workspace;
use t3coder_server::local::{ProviderCatalog, Session};

#[derive(Debug)]
pub(super) enum Message {
    Connected(Result<(Session, Workspace), String>),
    Workspace(Result<Workspace, String>),
    Providers(ProviderCatalog),
}

pub(super) enum Action {
    None,
    Connected(Task<Message>),
    WorkspaceChanged,
}

#[derive(Default)]
pub(super) struct Backend {
    pub session: Option<Session>,
    pub workspace: Workspace,
    pub providers: Option<ProviderCatalog>,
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
                Ok((session, workspace))
            }),
            Message::Connected,
        )
    }

    pub(super) fn update(&mut self, message: Message) -> Action {
        match message {
            Message::Connected(Ok((session, workspace))) => {
                self.connecting = false;
                self.session = Some(session.clone());
                self.workspace = workspace;
                Action::Connected(Task::run(events(session), |message| message))
            }
            Message::Connected(Err(error)) => {
                self.connecting = false;
                self.error = Some(error);
                Action::None
            }
            Message::Workspace(result) => {
                match result {
                    Ok(workspace) => {
                        self.error = None;
                        self.workspace = workspace;
                    }
                    Err(error) => self.error = Some(error),
                }
                Action::WorkspaceChanged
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
                    session.snapshot().map_err(|error| error.to_string()),
                ))
                .await
                .is_err()
        {
            return;
        }
        loop {
            let message = tokio::select! {
                Ok(()) = workspace.changed() => Message::Workspace(session.snapshot().map_err(|error| error.to_string())),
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
