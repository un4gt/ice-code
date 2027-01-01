use std::{
    collections::VecDeque,
    io,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use super::{Error, List, Result};
use crate::mcp::Caller;
use tokio::time::Instant;
use uuid::Uuid;

// Keep legacy offsets usable and all issued tokens exactly representable in JS.
pub(super) const FIRST_TOKEN: u64 = 1 << 52;
const MAX_CURSORS: usize = 64;
const LIFETIME: Duration = Duration::from_secs(300);

// Store order only. Each page rechecks visibility and reads current summaries.
#[derive(Default)]
pub(crate) struct ThreadPages(Mutex<VecDeque<Cursor>>);

struct Cursor {
    token: u64,
    created: Instant,
    client: Option<String>,
    thread: String,
    filters: List,
    order: Arc<[String]>,
    offset: usize,
}

impl ThreadPages {
    fn lock(&self) -> io::Result<MutexGuard<'_, VecDeque<Cursor>>> {
        let mut entries = self
            .0
            .lock()
            .map_err(|_| io::Error::other("Thread pages unavailable"))?;
        entries.retain(|entry| entry.created.elapsed() < LIFETIME);
        Ok(entries)
    }

    pub(super) fn resume(
        &self,
        caller: &Caller,
        filters: &List,
        token: u64,
    ) -> Result<(Arc<[String]>, usize)> {
        let entries = self.lock()?;
        let entry = entries.iter().find(|entry| {
            entry.token == token
                && entry.client == caller.client_id
                && entry.thread == caller.thread_id
                && &entry.filters == filters
        });
        let Some(entry) = entry else {
            return Err(Error::code(
                "invalid_cursor",
                "This thread list cursor expired or does not match the request. Restart without a cursor.",
            ));
        };
        Ok((entry.order.clone(), entry.offset))
    }

    pub(super) fn remember(
        &self,
        caller: &Caller,
        filters: &List,
        order: Arc<[String]>,
        offset: usize,
    ) -> Result<u64> {
        let mut entries = self.lock()?;
        if let Some(entry) = entries
            .iter()
            .find(|entry| Arc::ptr_eq(&entry.order, &order) && entry.offset == offset)
        {
            return Ok(entry.token);
        }
        let token = FIRST_TOKEN | (Uuid::new_v4().as_u128() as u64 & (FIRST_TOKEN - 1));
        if entries.len() == MAX_CURSORS {
            entries.pop_front();
        }
        entries.push_back(Cursor {
            token,
            created: Instant::now(),
            client: caller.client_id.clone(),
            thread: caller.thread_id.clone(),
            filters: filters.clone(),
            order,
            offset,
        });
        Ok(token)
    }
}
