//! Exclusive access to one existing native session. Reading history alone
//! does not imply that an adapter can safely transfer its writer.
use std::{io, path::Path};

use futures_util::future::BoxFuture;
use ice::orchestration::RunStatus;

pub struct NativeHistory<'a> {
    pub native_id: &'a str,
    pub cwd: &'a Path,
    /// The contiguous native segment already represented in Ice, oldest first.
    pub turns: &'a [String],
}

pub struct NativeTurn {
    pub id: String,
    pub prompt: String,
    pub response: String,
    pub started_at: i64,
    pub status: RunStatus,
}

pub trait NativeSessionHandoff: Send {
    /// Verify the stored boundary, then close this connection before returning.
    fn release(self, history: NativeHistory<'_>) -> BoxFuture<'_, io::Result<()>>;

    /// Acquire the original writer before reading. Return only completed history
    /// after the verified boundary, without submitting a turn or replaying tools.
    fn reclaim<'a>(
        &'a mut self,
        history: NativeHistory<'a>,
    ) -> BoxFuture<'a, io::Result<Vec<NativeTurn>>>;
}
