#[cfg(not(windows))]
use std::ffi::OsStr;
#[cfg(windows)]
use std::io::Write;
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    io,
    path::Path,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

use ice::terminal::Size;
use portable_pty::ExitStatus;
#[cfg(not(windows))]
use portable_pty::{Child, ChildKiller, CommandBuilder, MasterPty, PtySize};

use super::{Shared, history};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

const INPUT_QUEUE: usize = 32;
const STOP_TIMEOUT: Duration = Duration::from_millis(1500);

pub(super) struct Process {
    control: Arc<Mutex<Option<Control>>>,
    finished: mpsc::Receiver<()>,
}

#[cfg(not(windows))]
struct Control {
    input: mpsc::SyncSender<Vec<u8>>,
    master: Box<dyn MasterPty + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    #[cfg(unix)]
    pid: Option<u32>,
}

#[cfg(windows)]
struct Control {
    input: mpsc::SyncSender<Vec<u8>>,
    console: windows::PseudoConsole,
    pid: u32,
    job: Option<windows::Job>,
}

// Owns the child even if launching the supervising thread fails.
#[cfg(not(windows))]
struct ChildProcess(Option<Box<dyn Child + Send + Sync>>);

#[cfg(not(windows))]
impl ChildProcess {
    fn wait(&mut self) -> io::Result<ExitStatus> {
        let status = self.0.as_mut().expect("live PTY child").wait()?;
        self.0 = None;
        Ok(status)
    }
}

#[cfg(not(windows))]
impl Drop for ChildProcess {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Process {
    #[cfg(not(windows))]
    pub(super) fn start(
        shared: Arc<Shared>,
        cwd: &Path,
        size: Size,
        variables: &BTreeMap<String, String>,
    ) -> io::Result<Self> {
        Self::spawn(shared, size, command(cwd, variables)?)
    }

    #[cfg(windows)]
    pub(super) fn start(
        shared: Arc<Shared>,
        cwd: &Path,
        size: Size,
        variables: &BTreeMap<String, String>,
    ) -> io::Result<Self> {
        let shell = env::var_os("ICE_TERMINAL_SHELL")
            .filter(|value| !value.is_empty())
            .or_else(default_shell)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "No terminal shell is installed")
            })?;
        let name = Path::new(&shell)
            .file_stem()
            .unwrap_or(&shell)
            .to_string_lossy();
        let args: &[&str] =
            if name.eq_ignore_ascii_case("pwsh") || name.eq_ignore_ascii_case("powershell") {
                if load_powershell_profile(variables) {
                    &["-NoLogo", "-NoExit"]
                } else {
                    &["-NoLogo", "-NoProfile", "-NoExit"]
                }
            } else {
                &[]
            };
        let spawned = windows::spawn(&shell, args, cwd, size, variables)?;
        let windows::Spawned {
            console,
            reader,
            mut writer,
            mut child,
            pid,
            job,
            label,
        } = spawned;
        let (input, commands) = mpsc::sync_channel::<Vec<u8>>(INPUT_QUEUE);
        let dsr_input = input.clone();
        let control = Arc::new(Mutex::new(Some(Control {
            input,
            console,
            pid,
            job,
        })));
        let (finished, done) = mpsc::channel();
        let (start, ready) = mpsc::channel();
        let active = Arc::clone(&control);
        let data = Arc::clone(&shared);

        thread::Builder::new()
            .name("ice-pty".into())
            .spawn(move || {
                if ready.recv().is_err() {
                    return;
                }
                let result = thread::scope(|scope| {
                    scope.spawn(|| {
                        let mut handshake = windows::StartupHandshake::new(dsr_input);
                        history::read(reader, |text| {
                            handshake.filter(text, |out| data.output(out));
                        });
                        handshake.flush(|out| data.output(out));
                    });
                    scope.spawn(move || {
                        for bytes in commands {
                            if writer
                                .write_all(&bytes)
                                .and_then(|()| writer.flush())
                                .is_err()
                            {
                                break;
                            }
                        }
                    });
                    let status = child.wait().map(ExitStatus::with_exit_code);
                    drop(child);
                    // Keep reading while dropping the ConPTY master so its output pipe drains.
                    let live = active
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .take();
                    drop(live);
                    status
                });
                data.ended(result);
                let _ = finished.send(());
            })?;

        shared.started(Some(pid), label);
        let _ = start.send(());
        Ok(Self {
            control,
            finished: done,
        })
    }

    #[cfg(not(windows))]
    fn spawn(shared: Arc<Shared>, size: Size, command: CommandBuilder) -> io::Result<Self> {
        let label = Path::new(&command.get_argv()[0])
            .file_stem()
            .unwrap_or_else(|| OsStr::new("Shell"))
            .to_string_lossy()
            .chars()
            .take(128)
            .collect();
        let pty = portable_pty::native_pty_system()
            .openpty(pty_size(size))
            .map_err(io::Error::other)?;
        #[cfg(target_os = "linux")]
        let terminal_io = linux::Io::new(pty.master.as_ref())?;
        let reader = pty.master.try_clone_reader().map_err(io::Error::other)?;
        let mut writer = pty.master.take_writer().map_err(io::Error::other)?;
        let child = pty.slave.spawn_command(command).map_err(io::Error::other)?;
        drop(pty.slave);
        let pid = child.process_id();
        let (input, commands) = mpsc::sync_channel::<Vec<u8>>(INPUT_QUEUE);
        let control = Arc::new(Mutex::new(Some(Control {
            input,
            master: pty.master,
            killer: child.clone_killer(),
            #[cfg(unix)]
            pid,
        })));
        let mut child = ChildProcess(Some(child));
        let (finished, done) = mpsc::channel();
        let (start, ready) = mpsc::channel();
        let active = Arc::clone(&control);
        let data = Arc::clone(&shared);

        thread::Builder::new()
            .name("ice-pty".into())
            .spawn(move || {
                if ready.recv().is_err() {
                    return;
                }
                let result = thread::scope(|scope| {
                    #[cfg(target_os = "linux")]
                    let (reader, terminal_io) = (terminal_io.reader(reader), &terminal_io);
                    scope.spawn(|| history::read(reader, |text| data.output(text)));
                    scope.spawn(move || {
                        for bytes in commands {
                            #[cfg(target_os = "linux")]
                            let result = terminal_io.write_all(&mut writer, &bytes);
                            #[cfg(not(target_os = "linux"))]
                            let result = writer.write_all(&bytes).and_then(|()| writer.flush());
                            if result.is_err() {
                                break;
                            }
                        }
                    });
                    let status = child.wait();
                    drop(child);
                    let live = active
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .take();
                    #[cfg(target_os = "linux")]
                    {
                        if let Some(pid) = pid {
                            linux::terminate_jobs(pid);
                        }
                        terminal_io.finish();
                    }
                    drop(live);
                    status
                });
                data.ended(result);
                let _ = finished.send(());
            })?;

        shared.started(pid, label);
        let _ = start.send(());
        Ok(Self {
            control,
            finished: done,
        })
    }

    pub(super) fn write(&self, bytes: Vec<u8>) -> io::Result<()> {
        self.with_control(|control| {
            control.input.try_send(bytes).map_err(|error| match error {
                mpsc::TrySendError::Full(_) => {
                    io::Error::new(io::ErrorKind::WouldBlock, "Terminal input queue is full")
                }
                mpsc::TrySendError::Disconnected(_) => stopped(),
            })
        })
    }

    pub(super) fn resize(&self, size: Size) -> io::Result<()> {
        self.with_control(|control| {
            #[cfg(windows)]
            {
                control.console.resize(size)
            }
            #[cfg(not(windows))]
            {
                control
                    .master
                    .resize(pty_size(size))
                    .map_err(io::Error::other)
            }
        })
    }

    pub(super) fn stop(&mut self) -> io::Result<()> {
        self.kill();
        #[cfg(windows)]
        {
            match self.finished.recv_timeout(Duration::from_millis(250)) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let live = self
                        .control
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .take();
                    drop(live);
                }
            }
        }
        match self.finished.recv_timeout(STOP_TIMEOUT) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => Ok(()),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "The terminal process did not stop",
            )),
        }
    }

    fn kill(&self) {
        let _ = self.with_control(|control| {
            #[cfg(unix)]
            {
                use rustix::process::{Pid, Signal, kill_process, kill_process_group};
                if let Some(group) = control
                    .master
                    .process_group_leader()
                    .and_then(Pid::from_raw)
                {
                    let _ = kill_process_group(group, Signal::KILL);
                }
                if let Some(pid) = control.pid.and_then(|pid| Pid::from_raw(pid as i32)) {
                    let _ = kill_process(pid, Signal::KILL);
                }
                control.killer.kill()
            }
            #[cfg(windows)]
            {
                if let Some(job) = &control.job {
                    job.terminate();
                }
                windows::terminate_pid(control.pid);
                Ok(())
            }
            #[cfg(all(not(unix), not(windows)))]
            {
                control.killer.kill()
            }
        });
    }

    fn with_control<T>(&self, action: impl FnOnce(&mut Control) -> io::Result<T>) -> io::Result<T> {
        let mut control = self
            .control
            .lock()
            .map_err(|_| io::Error::other("Terminal is unavailable"))?;
        action(control.as_mut().ok_or_else(stopped)?)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::terminal::Manager;
    use ice::terminal::{EventKind, Key};

    #[tokio::test]
    async fn close_reaps_the_shell_and_terminates_its_background_job() {
        let work = tempfile::tempdir().unwrap();
        let size = Size::default();
        let manager = Manager::new();
        let mut events = manager.events();
        let shared = Arc::new(Shared::new(
            Key {
                thread_id: "thread".into(),
                terminal_id: "term-1".into(),
            },
            work.path().to_owned(),
            size,
            Arc::clone(&manager.notifications),
        ));
        let mut command = CommandBuilder::new("/bin/sh");
        command.cwd(work.path());
        let mut process = Process::spawn(Arc::clone(&shared), size, command).unwrap();
        let pid = shared.snapshot(0).pid.unwrap();
        process
            .write(b"sleep 60 & printf 'ICE_BG=%s\\n' \"$!\"; sleep 60\r".to_vec())
            .unwrap();
        let background = tokio::time::timeout(Duration::from_secs(5), async {
            let mut output = String::new();
            loop {
                let event = events.recv().await.unwrap();
                if let EventKind::Output(text) = &event.kind {
                    output.push_str(text);
                    if let Some(pid) = output
                        .lines()
                        .filter_map(|line| line.rsplit_once("ICE_BG="))
                        .find_map(|(_, pid)| pid.trim().parse::<u32>().ok())
                    {
                        break pid;
                    }
                }
            }
        })
        .await
        .expect("background shell job started");

        process.stop().unwrap();
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
        let stat = format!("/proc/{background}/stat");
        tokio::time::timeout(Duration::from_secs(2), async {
            while std::fs::read_to_string(&stat).is_ok_and(|contents| {
                let (_, fields) = contents.rsplit_once(')').unwrap();
                fields.split_ascii_whitespace().next() != Some("Z")
            }) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("background job stopped");
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.kill();
    }
}

fn stopped() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "Terminal is not running")
}

#[cfg(not(windows))]
fn pty_size(size: Size) -> PtySize {
    PtySize {
        cols: size.cols,
        rows: size.rows,
        pixel_width: 0,
        pixel_height: 0,
    }
}

#[cfg(not(windows))]
fn command(cwd: &Path, variables: &BTreeMap<String, String>) -> io::Result<CommandBuilder> {
    let shell = env::var_os("ICE_TERMINAL_SHELL")
        .filter(|value| !value.is_empty())
        .or_else(default_shell)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No terminal shell is installed"))?;
    let mut command = CommandBuilder::new(&shell);
    command.cwd(cwd);
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    for (key, value) in variables {
        command.env(key, value);
    }
    Ok(command)
}

#[cfg(windows)]
fn load_powershell_profile(variables: &BTreeMap<String, String>) -> bool {
    let no_profile = variables
        .get("ICE_TERMINAL_NO_PROFILE")
        .map(OsString::from)
        .or_else(|| env::var_os("ICE_TERMINAL_NO_PROFILE"));
    if no_profile.is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true")) {
        return false;
    }
    let load_profile = variables
        .get("ICE_TERMINAL_LOAD_PROFILE")
        .map(OsString::from)
        .or_else(|| env::var_os("ICE_TERMINAL_LOAD_PROFILE"));
    !load_profile.is_some_and(|value| value == "0" || value.eq_ignore_ascii_case("false"))
}

#[cfg(windows)]
fn default_shell() -> Option<OsString> {
    let path = env::var_os("PATH").unwrap_or_default();
    ["pwsh.exe", "powershell.exe"]
        .iter()
        .find_map(|program| {
            env::split_paths(&path)
                .map(|directory| directory.join(program))
                .find(|candidate| candidate.is_file())
                .map(|candidate| candidate.into_os_string())
        })
        .or_else(|| env::var_os("ComSpec").filter(|value| !value.is_empty()))
        .or_else(|| Some("cmd.exe".into()))
}

#[cfg(not(windows))]
fn default_shell() -> Option<OsString> {
    env::var_os("SHELL")
        .filter(|value| Path::new(value).is_file())
        .or_else(|| {
            ["/bin/bash", "/bin/sh"]
                .into_iter()
                .find(|path| Path::new(path).is_file())
                .map(Into::into)
        })
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use crate::terminal::Manager;
    use ice::terminal::{EventKind, Key};
    use std::time::Instant;

    #[test]
    fn powershell_profile_loads_by_default_and_honors_opt_out() {
        let mut vars = BTreeMap::new();
        if env::var_os("ICE_TERMINAL_NO_PROFILE").is_none()
            && env::var_os("ICE_TERMINAL_LOAD_PROFILE").is_none()
        {
            assert!(load_powershell_profile(&vars));
        }
        vars.insert("ICE_TERMINAL_NO_PROFILE".into(), "1".into());
        assert!(!load_powershell_profile(&vars));
        vars.clear();
        vars.insert("ICE_TERMINAL_LOAD_PROFILE".into(), "false".into());
        assert!(!load_powershell_profile(&vars));
    }

    #[tokio::test]
    async fn windows_terminal_unblocks_conpty_and_stops_promptly() -> io::Result<()> {
        let work = tempfile::tempdir()?;
        let size = Size::default();
        let manager = Manager::new();
        let mut events = manager.events();
        let shared = Arc::new(Shared::new(
            Key {
                thread_id: "thread".into(),
                terminal_id: "win-term-1".into(),
            },
            work.path().to_owned(),
            size,
            Arc::clone(&manager.notifications),
        ));
        let started = Instant::now();
        let vars = BTreeMap::from([("ICE_TERMINAL_NO_PROFILE".into(), "1".into())]);
        let mut process = Process::start(Arc::clone(&shared), work.path(), size, &vars)?;
        let saw_ready = tokio::time::timeout(Duration::from_secs(5), async {
            let mut output = String::new();
            let mut sent_echo = false;
            loop {
                match events.recv().await {
                    Ok(event) => {
                        if let EventKind::Output(text) = &event.kind {
                            output.push_str(text);
                            if !sent_echo && (output.contains('>') || output.contains("PS ")) {
                                sent_echo = true;
                                let _ = process.write(b"echo ICE_READY\r\n".to_vec());
                            }
                            if output.contains("ICE_READY") {
                                return true;
                            }
                        }
                    }
                    Err(_) => return false,
                }
            }
        })
        .await
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                format!("ConPTY stalled for {:?}", started.elapsed()),
            )
        })?;
        assert!(saw_ready, "expected shell output");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "terminal startup took {:?}",
            started.elapsed()
        );

        let stopping = Instant::now();
        process.stop()?;
        assert!(
            stopping.elapsed() < Duration::from_secs(2),
            "terminal stop took {:?}",
            stopping.elapsed()
        );
        Ok(())
    }
}
