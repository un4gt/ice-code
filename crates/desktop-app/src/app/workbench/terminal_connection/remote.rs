use super::{Command, Driver, EventKind, Message, SinkExt, Task, mpsc, stream};
use ice_desktop_client::remote::{Remote, terminal::Terminal};
use std::{io, sync::Arc, time::Duration};

pub(super) fn start(remote: Remote) -> Driver {
    let (commands, mut incoming) = mpsc::unbounded_channel();
    let events = stream::channel(16, async move |mut out| {
        let mut view = 0;
        let mut terminal = None;
        loop {
            let result = tokio::select! {
                command = incoming.recv() => match command {
                    None => break,
                    Some(Command::Attach { view: next, target, size, restart, resume }) => {
                        view = next;
                        terminal = None;
                        let Some(target) = target else { continue };
                        match remote.attach_terminal(&target.key, &target.cwd, size, restart, resume).await {
                            Ok(socket) => {
                                terminal = Some(socket);
                                continue;
                            }
                            Err(error) => Err(error),
                        }
                    }
                    Some(Command::Close(key)) => {
                        let result = remote.close_terminal(&key).await.map_err(|err| err.to_string());
                        Ok(Message::Closed { key, result })
                    }
                    Some(command) => {
                        let Some(socket) = terminal.as_mut() else { continue };
                        let send = async {
                            match command {
                                Command::Write { view: id, bytes, reply } if id == view => socket.write(&bytes, reply).await,
                                Command::Resize { view: id, size } if id == view => socket.resize(size).await,
                                Command::Clear { view: id } if id == view => socket.clear().await,
                                _ => Ok(()),
                            }
                        };
                        match tokio::time::timeout(Duration::from_secs(10), send).await {
                            Ok(Ok(())) => continue,
                            Ok(Err(error)) => Err(error),
                            Err(error) => Err(io::Error::new(io::ErrorKind::TimedOut, error)),
                        }
                    }
                },
                event = next_event(&mut terminal) => event.map(|event| Message::Event {view, event: Arc::new(event)}),
            };
            let message = match result {
                Ok(message) => {
                    if matches!(&message, Message::Event { event, .. } if matches!(event.kind, EventKind::Closed))
                    {
                        terminal = None;
                    }
                    message
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::PermissionDenied
                            | io::ErrorKind::InvalidData
                            | io::ErrorKind::InvalidInput
                    ) =>
                {
                    Message::Failed {
                        view,
                        error: error.to_string(),
                    }
                }
                Err(error) => {
                    // In-flight input may already have reached the PTY. Only reconnect the stream.
                    terminal = None;
                    Message::Disconnected {
                        view,
                        error: error.to_string(),
                    }
                }
            };
            if out.send(message).await.is_err() {
                break;
            }
        }
    });
    (commands, Task::run(events, |message| message))
}

async fn next_event(terminal: &mut Option<Terminal>) -> io::Result<ice::terminal::Event> {
    match terminal {
        Some(terminal) => terminal.next_event().await,
        None => std::future::pending().await,
    }
}
