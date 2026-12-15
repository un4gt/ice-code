use std::{
    env, io,
    net::SocketAddr,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::Duration,
};

pub fn executable() -> Option<PathBuf> {
    if let Ok(path) = headless_chrome::browser::default_executable() {
        return Some(path);
    }
    #[cfg(windows)]
    for root in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"]
        .into_iter()
        .filter_map(env::var_os)
    {
        for name in [
            r"Google\Chrome\Application\chrome.exe",
            r"Microsoft\Edge\Application\msedge.exe",
            r"Chromium\Application\chrome.exe",
        ] {
            let path = PathBuf::from(&root).join(name);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    let paths = env::var_os("PATH")?;
    for root in env::split_paths(&paths).filter(|p| p.is_absolute()) {
        for name in [
            "chromium",
            "chromium-browser",
            "google-chrome",
            "google-chrome-stable",
            "microsoft-edge",
            "microsoft-edge-stable",
            "msedge",
            "chrome",
        ] {
            let path = root.join(format!("{name}{}", env::consts::EXE_SUFFIX));
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

pub(super) struct Process {
    child: Child,
    #[cfg(windows)]
    job: Option<std::os::windows::io::OwnedHandle>,
    profile: tempfile::TempDir,
}

impl Process {
    pub fn launch(proxy: SocketAddr) -> io::Result<Self> {
        let exe = executable().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "No Chrome, Edge or Chromium executable found",
            )
        })?;
        let profile = tempfile::Builder::new().prefix("ice-html-osr-").tempdir()?;
        let mut cmd = Command::new(exe);
        cmd.args([
            "--headless=new",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-sync",
            "--disable-extensions",
            "--disable-component-update",
            "--disable-quic",
            "--disable-features=Translate,msEdgeFirstRunExperience",
            "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
            "--proxy-bypass-list=<-loopback>",
            "--remote-debugging-port=0",
            "--remote-debugging-address=127.0.0.1",
            "--mute-audio",
            "--password-store=basic",
        ])
        .arg(format!("--proxy-server=socks5://{proxy}"))
        .arg(format!("--user-data-dir={}", profile.path().display()))
        .arg("about:blank")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let child = cmd.spawn()?;
        let process = Self {
            child,
            profile,
            #[cfg(windows)]
            job: None,
        };
        #[cfg(windows)]
        {
            let mut process = process;
            process.job = Some(job(&process.child)?);
            Ok(process)
        }
        #[cfg(not(windows))]
        Ok(process)
    }

    pub async fn endpoint(&mut self) -> io::Result<String> {
        let path = self.profile.path().join("DevToolsActivePort");
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Err(io::Error::other(format!(
                    "Chromium exited during startup ({status})"
                )));
            }
            if let Ok(text) = std::fs::read_to_string(&path) {
                let mut lines = text.lines();
                if let (Some(port), Some(url)) = (
                    lines.next().and_then(|s| s.parse::<u16>().ok()),
                    lines.next(),
                ) && url.starts_with("/devtools/browser/")
                {
                    return Ok(format!("ws://127.0.0.1:{port}{url}"));
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    pub async fn wait(&mut self) {
        for _ in 0..25 {
            if self.child.try_wait().ok().flatten().is_some() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        #[cfg(windows)]
        drop(self.job.take());
        if self.child.try_wait().ok().flatten().is_none() {
            #[cfg(unix)]
            // SAFETY: launch created a dedicated group led by our unreaped child.
            unsafe {
                libc::kill(-(self.child.id() as i32), libc::SIGKILL);
            }
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
        // Windows may keep profile files locked briefly while the job's
        // remaining utility processes exit. TempDir retries once more on drop.
        #[cfg(windows)]
        for _ in 0..6 {
            match std::fs::remove_dir_all(self.profile.path()) {
                Ok(()) => break,
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                Err(_) => std::thread::sleep(Duration::from_millis(30)),
            }
        }
    }
}

#[cfg(windows)]
fn job(child: &Child) -> io::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    // SAFETY: the unnamed job is exclusively owned here, and both handles
    // outlive the calls. Closing the last job handle kills all its children.
    unsafe {
        let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(handle);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(),
            size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(handle, child.as_raw_handle()) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }
}
