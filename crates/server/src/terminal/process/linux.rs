use std::{
    fs,
    io::{self, Read, Write},
    os::fd::{BorrowedFd, OwnedFd},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use portable_pty::MasterPty;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
    io::{Errno, fcntl_dupfd_cloexec},
    process::{Pid, PidfdFlags, Signal, kill_process, pidfd_open, pidfd_send_signal},
};

const POLL_INTERVAL: Timespec = Timespec {
    tv_sec: 0,
    tv_nsec: 100_000_000,
};
const TAIL_BYTES: usize = 64 * 1024;

/// Linux PTYs can remain readable after the shell has exited when a child inherited the slave.
pub(super) struct Io {
    master: OwnedFd,
    finished: AtomicBool,
}

impl Io {
    pub(super) fn new(master: &dyn MasterPty) -> io::Result<Self> {
        let fd = master
            .as_raw_fd()
            .ok_or_else(|| io::Error::other("PTY has no master descriptor"))?;
        // MasterPty owns this descriptor throughout the call. Its clones share the file flags.
        let fd = unsafe { BorrowedFd::borrow_raw(fd) };
        let master = fcntl_dupfd_cloexec(fd, 0)?;
        fcntl_setfl(&master, fcntl_getfl(&master)? | OFlags::NONBLOCK)?;
        Ok(Self {
            master,
            finished: AtomicBool::new(false),
        })
    }

    pub(super) fn finish(&self) {
        self.finished.store(true, Ordering::Release);
    }

    pub(super) fn reader<R: Read>(&self, reader: R) -> impl Read + use<'_, R> {
        Reader {
            tty: self,
            inner: reader,
            tail: TAIL_BYTES,
        }
    }

    pub(super) fn write_all(&self, writer: &mut impl Write, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() && !self.is_finished() {
            match writer.write(bytes) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(count) => bytes = &bytes[count..],
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    self.wait(PollFlags::OUT)?
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }

    fn wait(&self, events: PollFlags) -> io::Result<()> {
        match poll(
            &mut [PollFd::new(&self.master, events)],
            Some(&POLL_INTERVAL),
        ) {
            Ok(_) | Err(Errno::INTR) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

struct Reader<'a, R> {
    tty: &'a Io,
    inner: R,
    tail: usize,
}

impl<R: Read> Read for Reader<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        loop {
            let finished = self.tty.is_finished();
            let limit = if finished {
                bytes.len().min(self.tail)
            } else {
                bytes.len()
            };
            if limit == 0 {
                return Ok(0);
            }
            match self.inner.read(&mut bytes[..limit]) {
                Ok(count) => {
                    if finished {
                        self.tail -= count;
                    }
                    return Ok(count);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock && !finished => {
                    self.tty.wait(PollFlags::IN)?
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(0),
                Err(error) => return Err(error),
            }
        }
    }
}

pub(super) fn terminate_jobs(shell: u32) {
    let Ok(processes) = fs::read_dir("/proc") else {
        return;
    };
    for process in processes.flatten() {
        let Some(pid) = process
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
            .filter(|pid| *pid > 0)
            .and_then(Pid::from_raw)
        else {
            continue;
        };
        let path = process.path().join("stat");
        if session_id(&path) != Some(shell) {
            continue;
        }
        match pidfd_open(pid, PidfdFlags::empty()) {
            Ok(handle) if session_id(&path) == Some(shell) => {
                let _ = pidfd_send_signal(&handle, Signal::KILL);
            }
            Err(Errno::NOSYS) if session_id(&path) == Some(shell) => {
                let _ = kill_process(pid, Signal::KILL);
            }
            _ => {}
        }
    }
}

fn session_id(stat: &Path) -> Option<u32> {
    let contents = fs::read(stat).ok()?;
    // The command name in /proc/<pid>/stat can contain spaces and parentheses.
    let command_end = contents.iter().rposition(|byte| *byte == b')')?;
    let fields = std::str::from_utf8(&contents[command_end + 1..]).ok()?;
    fields.split_ascii_whitespace().nth(3)?.parse().ok()
}
