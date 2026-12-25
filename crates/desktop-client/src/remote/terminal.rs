//! A terminal subscription and its input share a WebSocket. The server uses
//! that connection's viewer lease to arbitrate resize and terminal replies.
use super::{Remote, Socket, receive, request};
use ice::terminal::{Event, EventKind, Key, Size, Snapshot};
use iced::futures::SinkExt;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::VecDeque, io, path::Path, sync::Arc};
use tokio::time::{Duration, Instant, timeout, timeout_at};
use tokio_tungstenite::tungstenite::Message;

pub struct Terminal {
    socket: Socket,
    key: Key,
    writable: bool,
    next_id: u32,
    events: VecDeque<Event>,
    deadline: Instant,
    awaiting_pong: bool,
}

impl Remote {
    pub async fn attach_terminal(
        &self,
        key: &Key,
        cwd: &Path,
        size: Size,
        restart: bool,
        resume: bool,
    ) -> io::Result<Terminal> {
        let writable = self.allows("terminal:operate");
        let mut socket = self.socket().await?;
        let mut payload = json!({"threadId":key.thread_id, "terminalId":key.terminal_id});
        let method = if writable {
            payload["cwd"] = json!(cwd);
            payload["cols"] = json!(size.cols);
            payload["rows"] = json!(size.rows);
            payload["resume"] = json!(resume);
            payload["restartIfNotRunning"] = json!(restart);
            "terminal.attach"
        } else {
            "terminal.observe"
        };
        request(&mut socket, 1, method, payload).await?;
        Ok(Terminal {
            socket,
            key: key.clone(),
            writable,
            next_id: 2,
            events: VecDeque::new(),
            deadline: Instant::now() + Duration::from_secs(20),
            awaiting_pong: false,
        })
    }

    pub async fn close_terminal(&self, key: &Key) -> io::Result<()> {
        self.call(
            "terminal.close",
            json!({"threadId":key.thread_id, "terminalId":key.terminal_id}),
        )
        .await
    }
}

impl Terminal {
    async fn send(&mut self, method: &str, mut payload: Value) -> io::Result<()> {
        if !self.writable {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Read-only terminal",
            ));
        }
        payload["threadId"] = json!(self.key.thread_id);
        payload["terminalId"] = json!(self.key.terminal_id);
        let id = self.next_id;
        self.next_id = id.wrapping_add(1).max(2);
        request(&mut self.socket, id, method, payload).await
    }

    pub async fn write(&mut self, bytes: &[u8], reply: bool) -> io::Result<()> {
        // The binary RPC represents each byte with one Unicode code point.
        for chunk in bytes.chunks(65_536) {
            let data: String = chunk.iter().copied().map(char::from).collect();
            self.send(
                "terminal.write",
                json!({"data":data, "binary":true, "reply":reply}),
            )
            .await?;
        }
        Ok(())
    }

    pub async fn resize(&mut self, size: Size) -> io::Result<()> {
        self.send(
            "terminal.resize",
            json!({"cols":size.cols, "rows":size.rows}),
        )
        .await
    }

    pub async fn clear(&mut self) -> io::Result<()> {
        self.send("terminal.clear", json!({})).await
    }

    pub async fn next_event(&mut self) -> io::Result<Event> {
        loop {
            if let Some(event) = self.events.pop_front() {
                return Ok(event);
            }
            // After sleep a dead TCP connection can remain open. Probe only an
            // idle stream and keep the deadline across cancelled select branches.
            let mut frame = match timeout_at(self.deadline, receive(&mut self.socket)).await {
                Ok(frame) => frame?,
                Err(_) if !self.awaiting_pong => {
                    timeout(
                        Duration::from_secs(10),
                        self.socket.send(Message::text(r#"{"_tag":"Ping"}"#)),
                    )
                    .await
                    .map_err(|e| io::Error::new(io::ErrorKind::TimedOut, e))?
                    .map_err(io::Error::other)?;
                    self.awaiting_pong = true;
                    self.deadline = Instant::now() + Duration::from_secs(10);
                    continue;
                }
                Err(error) => return Err(io::Error::new(io::ErrorKind::TimedOut, error)),
            };
            self.awaiting_pong = false;
            self.deadline = Instant::now() + Duration::from_secs(30);
            if let Some(exit) = frame.get("exit") {
                if exit["_tag"] != "Success" {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        exit["cause"][0]["defect"]
                            .as_str()
                            .unwrap_or("Terminal request failed")
                            .to_owned(),
                    ));
                }
                if frame["requestId"] == 1 {
                    return Ok(Event {
                        key: self.key.clone(),
                        sequence: 0,
                        kind: EventKind::Closed,
                    });
                }
                continue;
            }
            if frame["requestId"] != 1 {
                continue;
            }
            for item in serde_json::from_value::<Vec<Update>>(frame["values"].take())? {
                self.events.push_back(item.event(&self.key)?);
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Update {
    #[serde(alias = "restarted")]
    Snapshot {
        snapshot: Snapshot,
    },
    Output {
        data: String,
        sequence: u64,
    },
    Activity {
        #[serde(flatten)]
        size: Size,
        label: String,
        sequence: u64,
    },
    Cleared {
        sequence: u64,
    },
    Exited {
        #[serde(rename = "exitCode")]
        exit_code: Option<u32>,
        sequence: u64,
    },
    Closed {
        #[serde(default)]
        sequence: u64,
    },
    Error {
        message: String,
        sequence: u64,
    },
}

impl Update {
    fn event(self, key: &Key) -> io::Result<Event> {
        let (sequence, kind) = match self {
            Self::Snapshot { snapshot } => {
                if snapshot.key != *key {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Terminal subscription target changed",
                    ));
                }
                snapshot.size.validate()?;
                (snapshot.sequence, EventKind::Restarted(Arc::new(snapshot)))
            }
            Self::Output { data, sequence } => (sequence, EventKind::Output(data.into())),
            Self::Activity {
                size,
                label,
                sequence,
            } => (
                sequence,
                EventKind::Resized {
                    size: size.validate()?,
                    label,
                },
            ),
            Self::Cleared { sequence } => (sequence, EventKind::Cleared),
            Self::Exited {
                exit_code,
                sequence,
            } => (sequence, EventKind::Exited(exit_code)),
            Self::Closed { sequence } => (sequence, EventKind::Closed),
            Self::Error { message, sequence } => (sequence, EventKind::Error(message)),
        };
        Ok(Event {
            key: key.clone(),
            sequence,
            kind,
        })
    }
}
