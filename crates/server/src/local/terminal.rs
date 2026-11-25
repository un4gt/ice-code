use std::{io, path::PathBuf};

use t3coder_core::terminal::{Key, MAX_HISTORY_BYTES, Size};

use super::{Session, TerminalAttachment};
use crate::terminal::{Launch, OpenMode};

impl Session {
    pub fn attach_terminal(
        &self,
        key: Key,
        cwd: PathBuf,
        size: Size,
        restart: bool,
    ) -> io::Result<TerminalAttachment> {
        let events = self.0.terminals.events();
        let opened = self
            .0
            .open_terminal(
                key,
                Launch {
                    cwd: Some(cwd),
                    cols: Some(size.cols),
                    rows: Some(size.rows),
                    ..Launch::default()
                },
                OpenMode::Attach {
                    resume: false,
                    restart,
                },
                MAX_HISTORY_BYTES,
            )?
            .expect("fresh attach returns a snapshot");
        Ok(TerminalAttachment::new(opened, events))
    }

    pub fn write_terminal(
        &self,
        key: &Key,
        bytes: Vec<u8>,
        reply: bool,
        viewer: u64,
    ) -> io::Result<()> {
        self.0.terminals.write(key, bytes, reply, Some(viewer))
    }

    pub fn resize_terminal(&self, key: &Key, size: Size, viewer: u64) -> io::Result<()> {
        self.0.terminals.resize(key, size, Some(viewer))
    }

    pub fn clear_terminal(&self, key: &Key) -> io::Result<()> {
        self.0.terminals.clear(key)
    }

    pub fn close_terminal(&self, key: &Key) -> io::Result<()> {
        self.0
            .terminals
            .close(&key.thread_id, Some(&key.terminal_id), true)
    }
}
