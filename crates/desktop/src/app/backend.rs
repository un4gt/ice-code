use std::{io, path::PathBuf, time::Duration};

use ice::orchestration::{RunStatus, Workspace};
use ice_code_server::local::{ProviderCatalogs, Session};
use ice_code_server::sharing::Sharing;
use iced::{
    Task,
    futures::{SinkExt, Stream},
    stream,
};

#[derive(Debug)]
pub(super) struct Connection {
    session: Session,
    workspace: Workspace,
    sharing: Result<Sharing, String>,
}

#[derive(Debug)]
pub(super) enum Message {
    Connected(Result<Box<Connection>, String>),
    AccessChanged,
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
    pub sharing: Option<Sharing>,
    pub sharing_error: Option<String>,
    pub clients: Vec<ice_code_server::sharing::Client>,
    pub remote: Option<super::settings::providers::remote::Remote>,
    pub workspace: Workspace,
    pub providers: Option<ProviderCatalogs>,
    pub error: Option<String>,
    connecting: bool,
}

impl Backend {
    pub(super) fn is_connecting(&self) -> bool {
        self.connecting
    }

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
                let sharing = Sharing::start(&session, &userdata).map_err(|e| e.to_string());
                Ok(Box::new(Connection {
                    session,
                    workspace,
                    sharing,
                }))
            }),
            Message::Connected,
        )
    }

    pub(super) fn update(&mut self, message: Message) -> Action {
        match message {
            Message::Connected(Ok(connection)) => {
                let Connection {
                    session,
                    workspace,
                    sharing,
                } = *connection;
                self.connecting = false;
                self.session = Some(session.clone());
                let initial_sequence = workspace.sequence;
                self.workspace = workspace;
                let mut updates = Task::run(events(session, initial_sequence), |message| message);
                match sharing {
                    Ok(sharing) => {
                        let mut changes = sharing.changes();
                        match sharing.clients() {
                            Ok(clients) => self.clients = clients,
                            Err(error) => self.sharing_error = Some(error.to_string()),
                        }
                        let access = stream::channel(1, async move |mut output| {
                            while changes.changed().await.is_ok() {
                                if output.send(Message::AccessChanged).await.is_err() {
                                    break;
                                }
                            }
                        });
                        self.sharing = Some(sharing);
                        updates = Task::batch([updates, Task::run(access, |msg| msg)]);
                    }
                    Err(error) => self.sharing_error = Some(error),
                }
                Action::Connected(updates)
            }
            Message::Connected(Err(error)) => {
                self.connecting = false;
                self.error = Some(error);
                Action::None
            }
            Message::AccessChanged => {
                if let Some(sharing) = &self.sharing {
                    match sharing.clients() {
                        Ok(list) => {
                            self.clients = list;
                            self.sharing_error = None;
                        }
                        Err(e) => self.sharing_error = Some(e.to_string()),
                    }
                }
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
                                    && !thread.is_subagent()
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
        self.sharing.take();
        let Some(session) = self.session.take() else {
            return Task::none();
        };
        Task::future(async move { session.shutdown().await }).discard()
    }
}

// Coalesce bursty streaming workspace updates to ~30 Hz and keep at most one
// snapshot in flight so large workspaces do not stack multiple deep clones.
const WORKSPACE_COALESCE_INTERVAL: Duration = Duration::from_millis(33);

fn events(session: Session, initial_sequence: u64) -> impl Stream<Item = Message> {
    stream::channel(1, async move |mut output| {
        let mut workspace = session.workspace_changes();
        let mut providers = session.providers();
        let initial = providers.borrow_and_update().clone();
        if output.send(Message::Providers(initial)).await.is_err() {
            return;
        }
        let mut last_sent_sequence = initial_sequence;
        let current_sequence = *workspace.borrow_and_update();
        if current_sequence > last_sent_sequence {
            let snapshot = session
                .snapshot()
                .map(Box::new)
                .map_err(|error| error.to_string());
            if let Ok(ref ws) = snapshot {
                last_sent_sequence = ws.sequence;
            }
            if output.send(Message::Workspace(snapshot)).await.is_err() {
                return;
            }
        }
        let mut last_workspace_push = tokio::time::Instant::now()
            .checked_sub(WORKSPACE_COALESCE_INTERVAL)
            .unwrap_or_else(tokio::time::Instant::now);
        loop {
            enum Pending {
                Workspace,
                Providers,
            }
            let next = tokio::select! {
                Ok(()) = workspace.changed() => Pending::Workspace,
                Ok(()) = providers.changed() => Pending::Providers,
                else => break,
            };
            let message = match next {
                Pending::Providers => Message::Providers(providers.borrow_and_update().clone()),
                Pending::Workspace => {
                    let elapsed = last_workspace_push.elapsed();
                    if elapsed < WORKSPACE_COALESCE_INTERVAL {
                        tokio::time::sleep(WORKSPACE_COALESCE_INTERVAL - elapsed).await;
                    }
                    let seq = *workspace.borrow_and_update();
                    if seq <= last_sent_sequence {
                        continue;
                    }
                    let snapshot = session
                        .snapshot()
                        .map(Box::new)
                        .map_err(|error| error.to_string());
                    if let Ok(ref ws) = snapshot {
                        last_sent_sequence = ws.sequence;
                    }
                    last_workspace_push = tokio::time::Instant::now();
                    Message::Workspace(snapshot)
                }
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
