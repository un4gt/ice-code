//! Route each panel to its own environment, including managed WSL sessions.
mod remote;
use ice::terminal::{Event, EventKind, Key};
use ice_code_server::local::{Session, TerminalAttachment};
use ice_desktop_terminal::connection::{Command, Driver, Message};
use iced::{Task, futures::SinkExt, stream};
use std::sync::Arc;
use tokio::sync::mpsc;

use crate::app::backend;

pub(super) fn connector(state: &backend::Backend) -> Option<Box<dyn FnOnce() -> Driver + '_>> {
    if let Some(remote) = &state.remote {
        if remote.allows("terminal:operate") || remote.allows("terminal:read") {
            return Some(Box::new(move || remote::start(remote.clone())));
        }
        return None;
    }
    let session = state.session.as_ref()?;
    Some(Box::new(move || start(session.clone())))
}

fn start(session: Session) -> Driver {
    let (commands, mut incoming) = mpsc::unbounded_channel();
    let events = stream::channel(16, async move |mut out| {
        let (closed_tx, mut closed_rx) = mpsc::unbounded_channel();
        let mut connection = Connection {
            session,
            view: 0,
            attachment: None,
            closed: closed_tx,
        };
        loop {
            let message = tokio::select! {
                command = incoming.recv() => {
                    let Some(command) = command else { break };
                    connection.command(command).await
                }
                closed = closed_rx.recv() => {
                    if let Some(Message::Closed { key, result: Ok(()) }) = &closed
                        && connection
                            .attachment
                            .as_ref()
                            .is_some_and(|active| active.snapshot.key == *key)
                    {
                        connection.attachment = None;
                    }
                    closed
                }
                event = next_event(&mut connection.attachment) => {
                    if event.as_ref().is_none_or(|event| matches!(event.kind, EventKind::Closed)) {
                        connection.attachment = None;
                    }
                    event.map(|event| Message::Event { view: connection.view, event })
                }
            };
            if let Some(message) = message
                && out.send(message).await.is_err()
            {
                break;
            }
        }
    });
    (commands, Task::run(events, |message| message))
}

struct Connection {
    session: Session,
    view: u64,
    attachment: Option<TerminalAttachment>,
    closed: mpsc::UnboundedSender<Message>,
}

impl Connection {
    async fn command(&mut self, command: Command) -> Option<Message> {
        match command {
            Command::Attach {
                view,
                target,
                size,
                restart,
                ..
            } => {
                self.attachment = None;
                self.view = view;
                let target = target?;
                let session = self.session.clone();
                match backend::blocking(move || {
                    session.attach_terminal(target.key, target.cwd, size, restart)
                })
                .await
                {
                    Ok(mut attachment) => {
                        // The event stream only needs the key after attaching.
                        // Move the scrollback to the UI instead of copying it.
                        let history = std::mem::take(&mut attachment.snapshot.history);
                        let snapshot = Arc::new(ice::terminal::Snapshot {
                            history,
                            ..attachment.snapshot.clone()
                        });
                        self.attachment = Some(attachment);
                        Some(Message::Attached { view, snapshot })
                    }
                    Err(error) => Some(Message::Failed { view, error }),
                }
            }
            Command::Write { view, bytes, reply } => {
                let (key, viewer) = self.active(view)?;
                let session = self.session.clone();
                failed(
                    view,
                    backend::blocking(move || session.write_terminal(&key, bytes, reply, viewer))
                        .await,
                )
            }
            Command::Resize { view, size } => {
                let (key, viewer) = self.active(view)?;
                let session = self.session.clone();
                failed(
                    view,
                    backend::blocking(move || session.resize_terminal(&key, size, viewer)).await,
                )
            }
            Command::Clear { view } => {
                let (key, _) = self.active(view)?;
                let session = self.session.clone();
                failed(
                    view,
                    backend::blocking(move || session.clear_terminal(&key)).await,
                )
            }
            Command::Close(key) => {
                // Run PTY teardown concurrently so stopping one tab never stalls attaching another.
                let session = self.session.clone();
                let closed = self.closed.clone();
                tokio::spawn(async move {
                    let closing = key.clone();
                    let result = backend::blocking(move || session.close_terminal(&closing)).await;
                    let _ = closed.send(Message::Closed { key, result });
                });
                None
            }
        }
    }

    fn active(&self, view: u64) -> Option<(Key, u64)> {
        let attachment = self.attachment.as_ref().filter(|_| self.view == view)?;
        Some((attachment.snapshot.key.clone(), attachment.viewer()))
    }
}

async fn next_event(attachment: &mut Option<TerminalAttachment>) -> Option<Arc<Event>> {
    match attachment {
        Some(attachment) => attachment.next().await,
        None => std::future::pending().await,
    }
}

fn failed(view: u64, result: Result<(), String>) -> Option<Message> {
    result.err().map(|error| Message::Failed { view, error })
}
