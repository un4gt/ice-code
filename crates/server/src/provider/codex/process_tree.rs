use std::{
    ffi::c_void,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
    ptr,
};

use tokio::process::Child;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> RawHandle;
    fn AssignProcessToJobObject(job: RawHandle, process: RawHandle) -> i32;
    fn TerminateJobObject(job: RawHandle, exit_code: u32) -> i32;
}

/// Terminates descendants launched by a Codex command script when the connection closes.
pub(crate) struct ProcessTree(OwnedHandle);

impl ProcessTree {
    pub(crate) fn attach(child: &Child) -> io::Result<Self> {
        let process = child
            .raw_handle()
            .ok_or_else(|| io::Error::other("The Codex process has already exited"))?;
        // Null attributes and name create a private, non-inheritable job handle.
        let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        // CreateJobObjectW returned a new owned handle, and `child` keeps its process handle live.
        let job = unsafe { OwnedHandle::from_raw_handle(job) };
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(job))
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        // The job handle remains valid through the call and closes when the field is dropped.
        unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) };
    }
}
