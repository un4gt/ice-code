//! Command and event channel shared by terminal transports and the panel.
use ice::terminal::{Event, Key, Size, Snapshot};
use std::{path::PathBuf, sync::Arc};

pub type Driver = (
    tokio::sync::mpsc::UnboundedSender<Command>,
    iced::Task<Message>,
);

pub struct Target {
    pub key: Key,
    pub cwd: PathBuf,
}

pub enum Command {
    Attach {
        view: u64,
        target: Option<Target>,
        size: Size,
        restart: bool,
        resume: bool,
    },
    Write {
        view: u64,
        bytes: Vec<u8>,
        reply: bool,
    },
    Resize {
        view: u64,
        size: Size,
    },
    Clear {
        view: u64,
    },
    Close(Key),
}

#[derive(Clone, Debug)]
pub enum Message {
    Attached {
        view: u64,
        snapshot: Arc<Snapshot>,
    },
    Event {
        view: u64,
        event: Arc<Event>,
    },
    Failed {
        view: u64,
        error: String,
    },
    Disconnected {
        view: u64,
        error: String,
    },
    Closed {
        key: Key,
        result: Result<(), String>,
    },
}
