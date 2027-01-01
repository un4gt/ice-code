use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
};

use tokio::process::Child;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicProcessIdList,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject,
};

/// Owns the private job that terminates provider descendants when its handle closes.
pub struct ProcessTree {
    job: OwnedHandle,
    root_pid: u32,
}

// JOBOBJECT_BASIC_PROCESS_ID_LIST has a variable-length ULONG_PTR array.
// Bound the snapshot so cleanup never allocates based on the size of a job.
#[repr(C)]
struct JobProcesses {
    assigned: u32,
    written: u32,
    pids: [usize; 64],
}

impl ProcessTree {
    pub fn attach(child: &Child) -> io::Result<Self> {
        let root_pid = child
            .id()
            .ok_or_else(|| io::Error::other("The provider process has already exited"))?;
        let process = child
            .raw_handle()
            .ok_or_else(|| io::Error::other("The provider process has already exited"))?;
        // Null attributes and name create a private, non-inheritable job handle.
        let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        // CreateJobObjectW returned a new owned handle, and `child` keeps its process handle live.
        let job = unsafe { OwnedHandle::from_raw_handle(job) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // The buffer matches the information class and lives through the call.
        if unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                ptr::from_ref(&limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // Background supervisors can outlive the run that spawned them.
        // The root PID links their cleanup to this run without logging argv.
        if !tracing::Span::current().is_none() {
            tracing::info!(root_pid, "provider process attached to Windows job");
        }
        Ok(Self { job, root_pid })
    }

    fn processes(&self) -> io::Result<JobProcesses> {
        let mut list = JobProcesses {
            assigned: 0,
            written: 0,
            pids: [0; 64],
        };
        // The owned job stays live, and the buffer includes the two DWORDs
        // and space for exactly the pointer-sized IDs declared above.
        if unsafe {
            QueryInformationJobObject(
                self.job.as_raw_handle(),
                JobObjectBasicProcessIdList,
                ptr::from_mut(&mut list).cast(),
                size_of::<JobProcesses>() as u32,
                ptr::null_mut(),
            )
        } == 0
        {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(windows_sys::Win32::Foundation::ERROR_MORE_DATA as i32)
                || list.assigned == 0
            {
                return Err(error);
            }
        }
        Ok(list)
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        let snapshot = tracing::enabled!(tracing::Level::INFO).then(|| self.processes());
        // A forced stop reports failure. The job limit also covers abrupt host exit.
        let requested = unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) } != 0;
        if !requested {
            let error = io::Error::last_os_error();
            tracing::warn!(
                root_pid = self.root_pid,
                os_error = error.raw_os_error(),
                "Windows job termination request failed"
            );
        }
        match snapshot {
            Some(Ok(list)) if list.assigned > 0 || !tracing::Span::current().is_none() => {
                let count = (list.written as usize).min(list.pids.len());
                tracing::info!(
                    root_pid = self.root_pid,
                    active_before = list.assigned,
                    pids = ?&list.pids[..count],
                    truncated = count < list.assigned as usize,
                    termination_requested = requested,
                    "releasing Windows provider job"
                );
            }
            Some(Err(error)) => tracing::warn!(
                root_pid = self.root_pid,
                os_error = error.raw_os_error(),
                termination_requested = requested,
                "could not list active processes before releasing Windows job"
            ),
            _ => {}
        }
    }
}

#[tokio::test]
async fn snapshot_includes_a_service_after_the_launcher_exits() -> io::Result<()> {
    use std::process::Stdio;
    use tokio::process::Command;
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    // Wait for the parent to join the job before spawning the service.
    let script = r#"
import subprocess, sys
sys.stdin.read()
service = subprocess.Popen(
    [sys.executable, "-I", "-S", "-c", "import time; time.sleep(15)"],
    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
)
print(service.pid)
"#;
    let mut launcher = Command::new("python")
        .args(["-I", "-S", "-c", script])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let tree = ProcessTree::attach(&launcher)?;
    drop(launcher.stdin.take());
    let output = launcher.wait_with_output().await?;
    assert!(output.status.success());
    let pid: usize = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .map_err(io::Error::other)?;
    let list = tree.processes()?;
    assert!(list.pids[..list.written as usize].contains(&pid));
    Ok(())
}
