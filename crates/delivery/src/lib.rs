//! Message delivery policy. Callers commit a draft before signalling a worker.
//! No provider I/O, storage, or client-specific state lives here.
mod dispatch;
mod queue;

pub use dispatch::{DeliveryMode, Request, Route, route};
pub use queue::{
    Start, can_resume, check_compaction, enqueue, hold, hold_pending, queue_follow_up, recover,
    release, remove, take_next,
};

fn invalid(message: &'static str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidInput, message)
}

#[cfg(test)]
mod tests;
