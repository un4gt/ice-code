use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex, Weak},
};

use uuid::Uuid;

use super::{Content, Document, Reply, chart, html_render};

const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
const MAX_ENTRIES: usize = 32;

#[derive(Default)]
pub(in crate::transcript) struct Cache {
    entries: VecDeque<Entry>,
}

struct Entry {
    reply: Uuid,
    path: String,
    mounted: bool,
    shared: Shared,
    state: Load,
}

pub(super) enum Load {
    Loading(Arc<Uuid>),
    Finished(Result<Arc<Document>, String>),
}

// This slot belongs to one path within a single transcript and origin. It
// never owns the content. Only workers for that path take the lock.
#[derive(Clone, Default)]
pub(super) struct Shared(Arc<Mutex<Weak<Content>>>);

impl Shared {
    pub(super) fn document(&self, source: String, published: bool) -> Arc<Document> {
        // Every reply has already passed the normal file or RPC access checks.
        // A different version at the same path must not replace older replies.
        let mut slot = self.0.lock().unwrap_or_else(|error| error.into_inner());
        let content = match slot.upgrade() {
            Some(existing) if existing.source.as_ref() == source => existing,
            _ => {
                let content = Arc::new(Content {
                    charts: chart::parse(&source).unwrap_or_default(),
                    source: source.into(),
                });
                *slot = Arc::downgrade(&content);
                content
            }
        };
        drop(slot);
        Arc::new(Document {
            card: published.then(|| html_render::Card::new(content.source.clone())),
            content,
            published,
            preview: Default::default(),
        })
    }
}

impl Cache {
    pub(super) fn get(&self, reply: Uuid, path: &str) -> Option<&Load> {
        self.entries
            .iter()
            .find(|entry| entry.reply == reply && entry.path == path)
            .map(|entry| &entry.state)
    }

    pub(super) fn begin(
        &mut self,
        reply: Uuid,
        path: &str,
        request: Uuid,
    ) -> Option<(Shared, Weak<Uuid>)> {
        if self.get(reply, path).is_some() {
            return None;
        }
        let shared = self
            .entries
            .iter()
            .find(|entry| entry.path == path)
            .map(|entry| entry.shared.clone())
            .unwrap_or_default();
        let token = Arc::new(request);
        let ticket = Arc::downgrade(&token);
        self.entries.push_back(Entry {
            reply,
            path: path.to_owned(),
            mounted: true,
            shared: shared.clone(),
            state: Load::Loading(token),
        });
        self.trim();
        Some((shared, ticket))
    }

    pub(in crate::transcript) fn finish(
        &mut self,
        reply: Uuid,
        path: &str,
        request: Uuid,
        result: Result<Arc<Document>, String>,
    ) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|entry| {
            entry.reply == reply
                && entry.path == path
                && matches!(&entry.state, Load::Loading(token) if **token == request)
        }) else {
            return false;
        };
        entry.state = Load::Finished(result);
        self.trim();
        true
    }

    pub(in crate::transcript) fn sync(
        &mut self,
        mounted: &HashSet<Uuid>,
        replies: &HashMap<Uuid, Reply>,
    ) {
        let mut changed = false;
        self.entries.retain_mut(|entry| {
            let now_mounted = mounted.contains(&entry.reply);
            changed |= entry.mounted != now_mounted;
            entry.mounted = now_mounted;
            if entry.mounted {
                // A streaming reply may replace or remove a reference.
                replies
                    .get(&entry.reply)
                    .is_some_and(|reply| reply.paths().any(|path| path == entry.path))
            } else {
                matches!(entry.state, Load::Finished(_))
            }
        });
        if !changed {
            return;
        }
        // Keep the relative recency of entries that are still offscreen.
        self.entries
            .make_contiguous()
            .sort_by_key(|entry| entry.mounted);
        self.trim();
    }

    pub(in crate::transcript) fn stats(&self) -> (usize, usize) {
        let mut seen = HashSet::new();
        let mut bytes = 0usize;
        for entry in &self.entries {
            if let Load::Finished(Ok(document)) = &entry.state
                && seen.insert(Arc::as_ptr(&document.content))
            {
                bytes = bytes.saturating_add(document.content.source.len());
            }
        }
        (self.entries.len(), bytes)
    }

    fn trim(&mut self) {
        // Mounted rows may temporarily exceed the budget. Evicting them would
        // cause the visibility sensor to load the same document on every frame.
        while self.entries.front().is_some_and(|entry| !entry.mounted)
            && (self.entries.len() > MAX_ENTRIES || self.stats().1 > MAX_SOURCE_BYTES)
        {
            self.entries.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_versions_share_content_but_not_cards() -> Result<(), &'static str> {
        let mut cache = Cache::default();
        let path = "chart.html";
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let request = Uuid::new_v4();
        let (a, _) = cache.begin(first, path, request).ok_or("first load")?;
        let (b, _) = cache.begin(second, path, request).ok_or("second load")?;
        let (left, right) = std::thread::scope(|scope| {
            let worker = scope.spawn(|| a.document("original".into(), true));
            let right = b.document("original".into(), true);
            worker.join().map(|left| (left, right))
        })
        .map_err(|_| "worker failed")?;
        assert!(Arc::ptr_eq(&left.content, &right.content));
        assert!(!Arc::ptr_eq(
            left.card.as_ref().ok_or("first card")?,
            right.card.as_ref().ok_or("second card")?
        ));
        assert!(cache.finish(first, path, request, Ok(left.clone())));
        assert!(cache.finish(second, path, request, Ok(right)));
        assert_eq!(cache.stats(), (2, "original".len()));
        let changed = a.document("edited".into(), true);
        assert_eq!(&*changed.content.source, "edited");
        assert_eq!(&*left.content.source, "original");
        Ok(())
    }

    #[test]
    fn scrolling_past_48_charts_charges_each_live_source_once() -> Result<(), &'static str> {
        const SOURCE_BYTES: usize = 512 * 1024;
        let source = " ".repeat(SOURCE_BYTES);
        for same_path in [true, false] {
            let mut cache = Cache::default();
            for index in 0..48 {
                let reply = Uuid::new_v4();
                let request = Uuid::new_v4();
                let path = format!("chart-{}.html", if same_path { 0 } else { index });
                let (shared, _) = cache
                    .begin(reply, &path, request)
                    .ok_or("missing request")?;
                let document = shared.document(source.clone(), false);
                assert!(cache.finish(reply, &path, request, Ok(document)));
                cache.sync(&HashSet::new(), &HashMap::new());
            }
            if same_path {
                assert_eq!(cache.stats(), (MAX_ENTRIES, SOURCE_BYTES));
            } else {
                assert_eq!(
                    cache.stats(),
                    (MAX_SOURCE_BYTES / SOURCE_BYTES, MAX_SOURCE_BYTES)
                );
            }
        }
        Ok(())
    }

    #[test]
    fn changed_origin_drops_pending_and_loaded_entries() -> Result<(), &'static str> {
        let mut charts = super::super::Charts::default();
        let reply = Uuid::new_v4();
        let request = Uuid::new_v4();
        charts.configure(Some("a".as_ref()), None, None, "thread");
        for (dir, published, thread) in [
            ("b", None, "thread"),
            ("b", Some("published".into()), "thread"),
            ("b", Some("published".into()), "next"),
        ] {
            let (shared, _) = charts.cache.begin(reply, "ready", request).ok_or("ready")?;
            let doc = shared.document("original".into(), false);
            let weak = Arc::downgrade(&doc);
            assert!(charts.cache.finish(reply, "ready", request, Ok(doc)));
            let (_, ticket) = charts
                .cache
                .begin(reply, "pending", request)
                .ok_or("pending")?;
            charts.configure(Some(dir.as_ref()), published, None, thread);
            assert!(weak.upgrade().is_none());
            assert!(ticket.upgrade().is_none());
            assert_eq!(charts.cache.stats(), (0, 0));
        }
        Ok(())
    }

    #[test]
    fn offscreen_loads_cannot_overwrite_a_new_request() -> Result<(), &'static str> {
        let mut cache = Cache::default();
        let reply = Uuid::new_v4();
        let old = Uuid::new_v4();
        let new = Uuid::new_v4();
        let (_, ticket) = cache.begin(reply, "a", old).ok_or("first request")?;
        cache.sync(&HashSet::new(), &HashMap::new());
        assert!(ticket.upgrade().is_none());
        cache.begin(reply, "a", new).ok_or("retry")?;
        assert!(!cache.finish(reply, "a", old, Err("stale".into())));
        assert!(cache.finish(reply, "a", new, Err("missing".into())));
        Ok(())
    }

    #[test]
    fn inactive_entries_obey_both_limits_and_mounted_content_survives() -> Result<(), &'static str>
    {
        let mut cache = Cache::default();
        let request = Uuid::new_v4();
        let id = Uuid::new_v4();
        cache.begin(id, "large", request).ok_or("large")?;
        let document = Arc::new(Document {
            content: Arc::new(Content {
                source: "x".repeat(MAX_SOURCE_BYTES + 1).into(),
                charts: vec![],
            }),
            card: None,
            published: false,
            preview: Default::default(),
        });
        let weak = Arc::downgrade(&document);
        assert!(cache.finish(id, "large", request, Ok(document)));
        assert!(weak.upgrade().is_some());
        cache.sync(&HashSet::new(), &HashMap::new());
        assert!(weak.upgrade().is_none());

        let oldest = Uuid::new_v4();
        let recent = Uuid::new_v4();
        for reply in [recent, oldest]
            .into_iter()
            .chain((2..MAX_ENTRIES).map(|_| Uuid::new_v4()))
        {
            cache.begin(reply, "small", request).ok_or("small")?;
            cache.finish(reply, "small", request, Err("missing".into()));
        }
        let mut reply = Reply::default();
        reply.sync(
            &format!(
                "{}{{\"path\":\"small\"}}{}",
                ice_workspace::visualization::PREFIX,
                ice_workspace::visualization::END
            ),
            false,
        );
        cache.sync(&HashSet::from([recent]), &HashMap::from([(recent, reply)]));
        cache.sync(&HashSet::new(), &HashMap::new());
        cache.begin(id, "last", request).ok_or("last")?;
        assert_eq!(cache.stats().0, MAX_ENTRIES);
        assert!(cache.get(recent, "small").is_some());
        assert!(cache.get(oldest, "small").is_none());
        Ok(())
    }
}
