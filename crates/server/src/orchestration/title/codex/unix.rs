use tokio::process::Child;

unsafe extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
}

/// Cleans up a launcher and its descendants before the launcher is reaped.
pub(super) struct ProcessGroup(Option<i32>);

impl ProcessGroup {
    pub(super) fn new(child: &Child) -> Self {
        Self(child.id().and_then(|id| i32::try_from(id).ok()))
    }

    pub(super) fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if let Some(group) = self.0 {
            // The child started a private process group with its PID. POSIX kill
            // addresses that group with a negative ID.
            unsafe { kill(-group, 9) }; // SIGKILL
        }
    }
}
