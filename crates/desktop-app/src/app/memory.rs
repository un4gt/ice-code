//! Low-cost counts only. Never format iced messages or load a conversation for diagnostics.
use super::Desktop;
use ice_desktop_platform::memory::Sample;
use std::{cell::Cell, time::SystemTime};

#[derive(Default)]
pub(super) struct Diagnostics {
    pub(super) updates: u64,
    pub(super) views: Cell<u64>,
    pub(super) subscriptions: Cell<usize>,
}

impl Desktop {
    pub(super) fn log_memory(&mut self, sample: Sample) {
        let updates = std::mem::take(&mut self.diagnostics.updates);
        let views = self.diagnostics.views.take();
        if !tracing::enabled!(tracing::Level::INFO) {
            return;
        }
        let remote = self.active_remote();
        let workbench = remote.map_or(&self.workbench, |workspace| &workspace.workbench);
        let cache = workbench.transcript_cache_stats();
        let (history_entries, history_bytes) =
            self.backend.workspace.threads.cached_history_stats();
        let captured_ms = sample
            .captured
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()
            .map(|duration| duration.as_millis() as u64);

        tracing::info!(
            pid = std::process::id(),
            reason = sample.reason,
            captured_ms,
            resident_bytes = sample.resident_bytes,
            peak_resident_bytes = sample.peak_resident_bytes,
            read_bytes = sample.read_bytes,
            private_resident_bytes = sample.private_resident_bytes,
            private_commit_bytes = sample.private_commit_bytes,
            handles = sample.handles,
            updates,
            views,
            subscriptions = self.diagnostics.subscriptions.get(),
            remotes = self.remotes.len(),
            active_remote = remote.is_some(),
            local_history_entries = history_entries,
            local_history_bytes = history_bytes,
            turns = cache.turns,
            window_turns = cache.window_turns,
            prompts = cache.prompts,
            replies = cache.replies,
            chart_entries = cache.chart_entries,
            chart_source_bytes = cache.chart_source_bytes,
            image_bytes = cache.image_bytes,
            attachment_bytes = cache.attachment_bytes,
            "desktop memory sample"
        );
    }
}
