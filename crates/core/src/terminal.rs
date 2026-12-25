//! Terminal session state shared by the local and Web clients.

use std::{io, path::PathBuf, sync::Arc};

use serde::Deserialize;

pub const DEFAULT_ID: &str = "term-1";
pub const MAX_HISTORY_BYTES: usize = 512 * 1024;
pub const MAX_WRITE_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Key {
    pub thread_id: String,
    pub terminal_id: String,
}

impl Key {
    pub fn validate(&self) -> io::Result<()> {
        if self.thread_id.trim().is_empty()
            || self.terminal_id.trim().is_empty()
            || self.terminal_id.encode_utf16().count() > 128
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "A thread ID and a terminal ID of at most 128 characters are required",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

impl Default for Size {
    fn default() -> Self {
        Self { cols: 80, rows: 24 }
    }
}

impl Size {
    pub fn validate(self) -> io::Result<Self> {
        if (1..=1000).contains(&self.cols) && (1..=500).contains(&self.rows) {
            Ok(self)
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Terminal size must be 1–1000 columns and 1–500 rows",
            ))
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Starting,
    Running,
    Exited,
    Error,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    #[serde(flatten)]
    pub key: Key,
    pub cwd: PathBuf,
    #[serde(flatten)]
    pub size: Size,
    pub status: Status,
    pub pid: Option<u32>,
    pub history: String,
    pub sequence: u64,
    pub exit_code: Option<u32>,
    pub label: String,
    pub updated_at: String,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Event {
    pub key: Key,
    pub sequence: u64,
    pub kind: EventKind,
}

#[derive(Clone, Debug)]
pub enum EventKind {
    Output(Arc<str>),
    Resized { size: Size, label: String },
    Restarted(Arc<Snapshot>),
    Cleared,
    Exited(Option<u32>),
    Closed,
    Error(String),
}
