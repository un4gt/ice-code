use std::{
    collections::BTreeMap,
    env,
    ffi::{OsStr, OsString, c_void},
    fs::File,
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr,
    sync::mpsc,
};

use ice::terminal::Size;
use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE, S_OK},
    System::{
        Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole},
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject, TerminateJobObject,
        },
        Pipes::CreatePipe,
        Threading::{
            CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
            DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess,
            INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcess,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, PROCESS_TERMINATE,
            ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess,
            UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

/// Native Windows ConPTY handle created with `dwFlags = 0`.
///
/// `portable-pty 0.9` hardcodes `PSEUDOCONSOLE_INHERIT_CURSOR | PSEUDOCONSOLE_RESIZE_QUIRK
/// | PSEUDOCONSOLE_WIN32_INPUT_MODE`, which stalls ConPTY startup for 3 seconds on Windows 11.
/// Passing `dwFlags = 0` matches Microsoft's ConPTY guidance, `alacritty_terminal`, and `node-pty`.
pub(super) struct PseudoConsole {
    handle: HPCON,
}

// SAFETY: HPCON is an opaque kernel pseudoconsole handle safe to move between threads.
unsafe impl Send for PseudoConsole {}

impl PseudoConsole {
    pub(super) fn resize(&self, size: Size) -> io::Result<()> {
        let hr = unsafe {
            ResizePseudoConsole(
                self.handle,
                COORD {
                    X: size.cols as i16,
                    Y: size.rows as i16,
                },
            )
        };
        if hr != S_OK {
            return Err(io::Error::other(format!(
                "ResizePseudoConsole failed: 0x{:08x}",
                hr as u32
            )));
        }
        Ok(())
    }
}

impl Drop for PseudoConsole {
    fn drop(&mut self) {
        unsafe { ClosePseudoConsole(self.handle) };
    }
}

/// Owns a private Windows Job Object so closing a terminal terminates the entire process tree.
pub(super) struct Job {
    handle: OwnedHandle,
}

impl Job {
    fn attach_handle(process: HANDLE) -> Option<Self> {
        let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if job.is_null() {
            return None;
        }
        let job = unsafe { OwnedHandle::from_raw_handle(job) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let configured = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                ptr::from_ref(&limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if configured == 0 {
            return None;
        }
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) } == 0 {
            return None;
        }
        Some(Self { handle: job })
    }

    pub(super) fn terminate(&self) {
        unsafe {
            let _ = TerminateJobObject(self.handle.as_raw_handle(), 1);
        }
    }
}

pub(super) struct ChildHandle {
    process: Option<OwnedHandle>,
}

impl ChildHandle {
    pub(super) fn wait(&mut self) -> io::Result<u32> {
        let Some(process) = self.process.take() else {
            return Ok(0);
        };
        unsafe {
            WaitForSingleObject(process.as_raw_handle(), INFINITE);
            let mut code: u32 = 0;
            if GetExitCodeProcess(process.as_raw_handle(), &mut code) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(code)
        }
    }
}

impl Drop for ChildHandle {
    fn drop(&mut self) {
        if let Some(process) = self.process.take() {
            unsafe {
                let _ = TerminateProcess(process.as_raw_handle(), 1);
                WaitForSingleObject(process.as_raw_handle(), 200);
            }
        }
    }
}

pub(super) struct Spawned {
    pub(super) console: PseudoConsole,
    pub(super) reader: File,
    pub(super) writer: File,
    pub(super) child: ChildHandle,
    pub(super) pid: u32,
    pub(super) job: Option<Job>,
    pub(super) label: String,
}

struct AttrList {
    buffer: Vec<u8>,
}

impl AttrList {
    fn new(console: HPCON) -> io::Result<Self> {
        let mut size: usize = 0;
        unsafe {
            InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut size);
        }
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0u8; size];
        let ptr = buffer.as_mut_ptr().cast::<c_void>() as LPPROC_THREAD_ATTRIBUTE_LIST;
        if unsafe { InitializeProcThreadAttributeList(ptr, 1, 0, &mut size) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let list = Self { buffer };
        let ok = unsafe {
            UpdateProcThreadAttribute(
                list.as_ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                console as *const c_void,
                size_of::<HPCON>(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(list)
    }

    fn as_ptr(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buffer.as_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST
    }
}

impl Drop for AttrList {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.as_ptr()) };
    }
}

pub(super) fn spawn(
    shell: &OsStr,
    args: &[&str],
    cwd: &Path,
    size: Size,
    variables: &BTreeMap<String, String>,
) -> io::Result<Spawned> {
    let label = Path::new(shell)
        .file_stem()
        .unwrap_or_else(|| OsStr::new("Shell"))
        .to_string_lossy()
        .chars()
        .take(128)
        .collect();

    let (pty_in_read, pty_in_write) = create_pipe()?;
    let (pty_out_read, pty_out_write) = create_pipe()?;

    let mut hpc: HPCON = 0;
    let hr = unsafe {
        CreatePseudoConsole(
            COORD {
                X: size.cols as i16,
                Y: size.rows as i16,
            },
            pty_in_read.as_raw_handle(),
            pty_out_write.as_raw_handle(),
            0,
            &mut hpc,
        )
    };
    if hr != S_OK {
        return Err(io::Error::other(format!(
            "CreatePseudoConsole failed: 0x{:08x}",
            hr as u32
        )));
    }
    let console = PseudoConsole { handle: hpc };
    // ConPTY holds its own references to these pipe ends; close ours so EOF works cleanly.
    drop(pty_in_read);
    drop(pty_out_write);

    let attrs = AttrList::new(console.handle)?;
    let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
    si.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
    si.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
    si.lpAttributeList = attrs.as_ptr();

    let mut cmdline = build_cmdline(shell, args);
    let mut env_block = build_environment_block(variables);
    let cwd_wide = wide_null(cwd.as_os_str());
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };

    let created = unsafe {
        CreateProcessW(
            ptr::null(),
            cmdline.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED,
            env_block.as_mut_ptr().cast(),
            cwd_wide.as_ptr(),
            &si.StartupInfo,
            &mut pi,
        )
    };
    if created == 0 {
        return Err(io::Error::last_os_error());
    }
    let thread = unsafe { OwnedHandle::from_raw_handle(pi.hThread) };
    let process = unsafe { OwnedHandle::from_raw_handle(pi.hProcess) };
    let pid = pi.dwProcessId;
    let job = Job::attach_handle(process.as_raw_handle());
    unsafe {
        ResumeThread(thread.as_raw_handle());
    }
    drop(thread);

    Ok(Spawned {
        console,
        reader: File::from(pty_out_read),
        writer: File::from(pty_in_write),
        child: ChildHandle {
            process: Some(process),
        },
        pid,
        job,
        label,
    })
}

pub(super) fn terminate_pid(pid: u32) {
    let process = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
    if process.is_null() {
        return;
    }
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    unsafe {
        let _ = TerminateProcess(process.as_raw_handle(), 1);
    }
}

fn create_pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let mut read: HANDLE = ptr::null_mut();
    let mut write: HANDLE = ptr::null_mut();
    if unsafe { CreatePipe(&mut read, &mut write, ptr::null(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let read = unsafe { OwnedHandle::from_raw_handle(read) };
    let write = unsafe { OwnedHandle::from_raw_handle(write) };
    Ok((read, write))
}

fn wide_null(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

fn quote_arg(arg: &OsStr) -> OsString {
    let text = arg.to_string_lossy();
    let needs_quotes = text.is_empty() || text.chars().any(|c| c == ' ' || c == '\t' || c == '"');
    if !needs_quotes {
        return arg.to_os_string();
    }
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in text.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..backslashes * 2 + 1 {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    for _ in 0..backslashes * 2 {
        out.push('\\');
    }
    out.push('"');
    OsString::from(out)
}

fn build_cmdline(program: &OsStr, args: &[&str]) -> Vec<u16> {
    let mut cmd = quote_arg(program);
    for arg in args {
        cmd.push(" ");
        cmd.push(quote_arg(OsStr::new(arg)));
    }
    wide_null(&cmd)
}

fn build_environment_block(overrides: &BTreeMap<String, String>) -> Vec<u16> {
    let mut merged: BTreeMap<String, (OsString, OsString)> = BTreeMap::new();
    for (key, value) in env::vars_os() {
        merged.insert(key.to_string_lossy().to_ascii_uppercase(), (key, value));
    }
    for (key, value) in [("TERM", "xterm-256color"), ("COLORTERM", "truecolor")] {
        merged.insert(
            key.to_ascii_uppercase(),
            (OsString::from(key), OsString::from(value)),
        );
    }
    for (key, value) in overrides {
        merged.insert(
            key.to_ascii_uppercase(),
            (OsString::from(key), OsString::from(value)),
        );
    }
    let mut block = Vec::new();
    for (key, value) in merged.into_values() {
        block.extend(key.encode_wide());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

const DSR_QUERY: &str = "\x1b[6n";
const DSR_REPLY: &[u8] = b"\x1b[1;1R";
const DA1_QUERY: &str = "\x1b[c";
const DA1_ZERO_QUERY: &str = "\x1b[0c";
const DA1_REPLY: &[u8] = b"\x1b[?1;2c";
const DA2_QUERY: &str = "\x1b[>c";
const DA2_ZERO_QUERY: &str = "\x1b[>0c";
const DA2_REPLY: &[u8] = b"\x1b[>0;10;1c";
const STARTUP_SCAN_LIMIT: usize = 4096;

#[derive(Clone, Copy)]
enum StartupProbe {
    Dsr,
    Da1,
    Da2,
}

/// Answers initial startup probes (`\x1b[6n` DSR cursor position, `\x1b[c` DA1 primary device
/// attributes, and `\x1b[>c` DA2 secondary device attributes) if emitted by ConPTY before any
/// frontend attaches.
pub(super) struct StartupHandshake {
    answered_dsr: bool,
    answered_da1: bool,
    answered_da2: bool,
    scanned: usize,
    pending: String,
    input: mpsc::SyncSender<Vec<u8>>,
}

impl StartupHandshake {
    pub(super) fn new(input: mpsc::SyncSender<Vec<u8>>) -> Self {
        Self {
            answered_dsr: false,
            answered_da1: false,
            answered_da2: false,
            scanned: 0,
            pending: String::new(),
            input,
        }
    }

    fn is_done(&self) -> bool {
        (self.answered_dsr && self.answered_da1 && self.answered_da2)
            || self.scanned >= STARTUP_SCAN_LIMIT
    }

    pub(super) fn filter(&mut self, chunk: &str, mut emit: impl FnMut(&str)) {
        if self.is_done() {
            emit(chunk);
            return;
        }

        let mut combined = std::mem::take(&mut self.pending);
        combined.push_str(chunk);
        let mut cursor = 0;

        while !self.is_done() {
            let rest = &combined[cursor..];
            let mut next: Option<(usize, usize, StartupProbe)> = None;
            let mut consider = |pos: usize, len: usize, probe: StartupProbe| {
                if next.is_none_or(|(best, _, _)| pos < best) {
                    next = Some((pos, len, probe));
                }
            };
            if !self.answered_dsr
                && let Some(pos) = rest.find(DSR_QUERY)
            {
                consider(pos, DSR_QUERY.len(), StartupProbe::Dsr);
            }
            if !self.answered_da1 {
                if let Some(pos) = rest.find(DA1_QUERY) {
                    consider(pos, DA1_QUERY.len(), StartupProbe::Da1);
                }
                if let Some(pos) = rest.find(DA1_ZERO_QUERY) {
                    consider(pos, DA1_ZERO_QUERY.len(), StartupProbe::Da1);
                }
            }
            if !self.answered_da2 {
                if let Some(pos) = rest.find(DA2_QUERY) {
                    consider(pos, DA2_QUERY.len(), StartupProbe::Da2);
                }
                if let Some(pos) = rest.find(DA2_ZERO_QUERY) {
                    consider(pos, DA2_ZERO_QUERY.len(), StartupProbe::Da2);
                }
            }
            let Some((rel_pos, len, probe)) = next else {
                break;
            };
            let before = &rest[..rel_pos];
            if !before.is_empty() {
                emit(before);
                self.scanned += before.len();
            }
            match probe {
                StartupProbe::Dsr => {
                    self.answered_dsr = true;
                    let _ = self.input.try_send(DSR_REPLY.to_vec());
                }
                StartupProbe::Da1 => {
                    self.answered_da1 = true;
                    let _ = self.input.try_send(DA1_REPLY.to_vec());
                }
                StartupProbe::Da2 => {
                    self.answered_da2 = true;
                    let _ = self.input.try_send(DA2_REPLY.to_vec());
                }
            }
            cursor += rel_pos + len;
        }

        let tail = &combined[cursor..];
        if self.is_done() {
            if !tail.is_empty() {
                emit(tail);
            }
            return;
        }

        let keep = partial_probe_suffix(
            tail,
            !self.answered_dsr,
            !self.answered_da1,
            !self.answered_da2,
        );
        let ready_len = tail.len() - keep;
        self.scanned += ready_len;
        if self.scanned >= STARTUP_SCAN_LIMIT {
            if !tail.is_empty() {
                emit(tail);
            }
            return;
        }

        if ready_len > 0 {
            emit(&tail[..ready_len]);
        }
        if keep > 0 {
            self.pending.push_str(&tail[ready_len..]);
        }
    }

    pub(super) fn flush(&mut self, mut emit: impl FnMut(&str)) {
        self.answered_dsr = true;
        self.answered_da1 = true;
        self.answered_da2 = true;
        if !self.pending.is_empty() {
            let tail = std::mem::take(&mut self.pending);
            emit(&tail);
        }
    }
}

fn partial_probe_suffix(text: &str, want_dsr: bool, want_da1: bool, want_da2: bool) -> usize {
    let mut best = 0;
    if want_dsr {
        for candidate in ["\x1b[6", "\x1b[", "\x1b"] {
            if text.ends_with(candidate) {
                best = best.max(candidate.len());
                break;
            }
        }
    }
    if want_da1 {
        for candidate in ["\x1b[0", "\x1b[", "\x1b"] {
            if text.ends_with(candidate) {
                best = best.max(candidate.len());
                break;
            }
        }
    }
    if want_da2 {
        for candidate in ["\x1b[>0", "\x1b[>", "\x1b[", "\x1b"] {
            if text.ends_with(candidate) {
                best = best.max(candidate.len());
                break;
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_handshake_answers_conpty_dsr_and_da1_probes_across_split_chunks() {
        let (tx, rx) = mpsc::sync_channel(4);
        let mut handshake = StartupHandshake::new(tx);
        let mut emitted = String::new();

        handshake.filter("\x1b[", |text| emitted.push_str(text));
        assert!(emitted.is_empty());
        assert!(rx.try_recv().is_err());

        handshake.filter("6n\x1b[1t", |text| emitted.push_str(text));
        assert_eq!(rx.try_recv().ok().as_deref(), Some(DSR_REPLY));
        assert_eq!(emitted, "\x1b[1t");

        handshake.filter("\x1b[c\x1b[1;1HPS C:\\> ", |text| emitted.push_str(text));
        assert_eq!(rx.try_recv().ok().as_deref(), Some(DA1_REPLY));
        assert_eq!(emitted, "\x1b[1t\x1b[1;1HPS C:\\> ");

        // Subsequent live DSR/DA1 queries pass through untouched to the frontend emulator.
        handshake.filter("\x1b[6n\x1b[c", |text| emitted.push_str(text));
        assert!(rx.try_recv().is_err());
        assert_eq!(emitted, "\x1b[1t\x1b[1;1HPS C:\\> \x1b[6n\x1b[c");

        // DA2 probe during startup is also answered across split chunks.
        handshake.filter("\x1b[>", |text| emitted.push_str(text));
        assert!(rx.try_recv().is_err());
        handshake.filter("0c!", |text| emitted.push_str(text));
        assert_eq!(rx.try_recv().ok().as_deref(), Some(DA2_REPLY));
        assert_eq!(emitted, "\x1b[1t\x1b[1;1HPS C:\\> \x1b[6n\x1b[c!");
    }
}
