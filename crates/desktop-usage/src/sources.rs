//! The desktop owns the environment list. Each row keeps its own request and
//! failure state, keyed by stable environment ID rather than by connection order.
use std::collections::BTreeSet;
use std::sync::Arc;

use ice::provider::ProviderCatalogs;
use ice_desktop_client::remote::Remote;
use iced::Task;

use super::{
    Action, Message, Period, Usage,
    data::{Environment, Environments, Provider},
    i18n, local_now,
};

pub type Sources = indexmap::IndexMap<Environment, Source>;

pub enum Connection {
    Local,
    Remote(Remote),
    Offline,
}

pub struct Source {
    pub(super) name: String,
    pub(super) connection: Connection,
    include_other: bool,
    pub(super) providers: BTreeSet<Provider>,
    pub(super) revision: u64,
    pub(super) pending: bool,
    pub(super) error: Option<String>,
    pub(super) request: Option<iced::task::Handle>,
}

impl Source {
    pub fn new(
        name: String,
        connection: Connection,
        include_other: bool,
        catalogs: Option<&ProviderCatalogs>,
    ) -> Self {
        let providers = catalogs
            .into_iter()
            .flat_map(|catalogs| catalogs.values())
            .filter(|catalog| catalog.enabled)
            .map(|catalog| Provider::for_driver(catalog.driver, catalog.command.as_deref()))
            .collect();
        Self {
            name,
            connection,
            include_other,
            providers,
            revision: 0,
            pending: false,
            error: None,
            request: None,
        }
    }

    fn same_origin(&self, next: &Self) -> bool {
        self.include_other == next.include_other
            && self.providers == next.providers
            && match (&self.connection, &next.connection) {
                (Connection::Local, Connection::Local)
                | (Connection::Offline, Connection::Offline) => true,
                (Connection::Remote(old), Connection::Remote(new)) => old.same_workspace(new),
                _ => false,
            }
    }

    fn reset(&mut self) {
        self.request = None;
        self.pending = false;
        self.revision = 0;
        self.error = None;
    }

    pub(super) fn offline(&self) -> bool {
        matches!(self.connection, Connection::Offline)
    }

    pub(super) fn status(&self) -> Option<&'static str> {
        let t = i18n::usage();
        if self.offline() {
            Some(t.offline)
        } else if self.pending {
            Some(t.scanning)
        } else if self.error.is_some() {
            Some(t.failed)
        } else if self.revision != 0 {
            Some(t.ready)
        } else {
            None
        }
    }
}

impl Usage {
    pub(super) fn names(&self) -> Environments {
        self.sources
            .iter()
            .map(|(&id, source)| (id, source.name.clone()))
            .collect()
    }

    pub fn show(&mut self, sources: Sources, filter: Option<Environment>) -> Action {
        if self.presence.is_open() {
            return Action::None;
        }
        self.clear_cached_data();
        self.presence.show();
        self.by_time = false;
        self.now = local_now();
        self.sources = sources;
        self.follow_all = filter.is_none();
        self.environments = self
            .sources
            .keys()
            .copied()
            .filter(|id| filter.is_none_or(|selected| selected == *id))
            .collect();
        self.load_selected()
    }

    pub fn sync_sources(&mut self, mut sources: Sources) -> Action {
        if !self.is_open() {
            return Action::None;
        }
        let mut changed = sources.len() != self.sources.len();
        for (id, mut old) in std::mem::take(&mut self.sources) {
            if let Some(next) = sources.get_mut(&id)
                && old.same_origin(next)
            {
                std::mem::swap(&mut old.name, &mut next.name);
                *next = old;
                continue;
            }
            if self.snapshots.remove(&id).is_some() {
                self.report_cache = Arc::default();
                self.price_error = None;
            }
            self.summaries.remove(&id);
            self.rate_tables.remove(&id);
            changed = true;
        }
        self.sources = sources;
        if !changed {
            return Action::None;
        }
        if self.follow_all {
            self.environments = self.sources.keys().copied().collect();
        } else {
            self.environments.retain(|id| self.sources.contains_key(id));
        }
        self.report = Arc::default();
        self.load_selected()
    }

    pub(super) fn refreshing(&self) -> bool {
        self.environments
            .iter()
            .any(|id| self.sources.get(id).is_some_and(|s| s.pending))
    }

    pub(super) fn can_refresh(&self) -> bool {
        !self.refreshing() && self.selected_sources().any(|(_, source)| !source.offline())
    }

    pub(super) fn refresh(&mut self) -> Action {
        if !self.can_refresh() {
            return Action::None;
        }
        let now = local_now();
        // A summary contains bucket indexes relative to its original window.
        if self.preferences.period == Period::Day
            || now.date() != self.now.date()
            || now.offset() != self.now.offset()
        {
            self.summaries.clear();
            self.report = Arc::default();
        }
        self.now = now;
        self.error = None;
        for (&id, source) in &mut self.sources {
            source.reset();
            if !self.environments.contains(&id) {
                self.summaries.remove(&id);
            }
        }
        self.load_selected()
    }

    pub(super) fn reload_summaries(&mut self) -> Action {
        // Local snapshots are independent of the period and the pricing overrides.
        self.summaries.clear();
        for source in self.sources.values_mut() {
            if matches!(source.connection, Connection::Remote(_)) {
                source.reset();
            }
        }
        self.load_selected()
    }

    pub(super) fn load_selected(&mut self) -> Action {
        let mut tasks = Vec::new();
        let mut local = None;
        let mut overrides = self.prices.overrides();
        for &id in &self.environments {
            let Some(source) = self.sources.get_mut(&id) else {
                continue;
            };
            if source.revision != 0 || source.offline() {
                continue;
            }
            self.source_revision = self.source_revision.wrapping_add(1);
            let revision = self.source_revision;
            source.revision = revision;
            source.pending = true;
            source.error = None;
            match &source.connection {
                Connection::Local => {
                    local = Some((revision, !self.snapshots.contains_key(&id)));
                }
                Connection::Remote(remote) => {
                    let period = self.preferences.period;
                    let now = self.now;
                    let prices = overrides.remove(&id).unwrap_or_default();
                    let load = |cached| {
                        let remote = remote.clone();
                        let prices = prices.clone();
                        Task::perform(
                            async move {
                                remote
                                    .usage_summary(period, now, cached, &prices)
                                    .await
                                    .map(Arc::new)
                                    .map_err(|error| error.to_string())
                            },
                            move |result| Message::RemoteSummary {
                                id,
                                revision,
                                cached,
                                result,
                            },
                        )
                    };
                    let request = if self.summaries.contains_key(&id) {
                        load(false)
                    } else {
                        load(true).chain(load(false))
                    };
                    let (task, handle) = request.abortable();
                    source.request = Some(handle.abort_on_drop());
                    tasks.push(task);
                }
                Connection::Offline => {}
            }
        }
        tasks.push(self.recalculate());
        let task = Task::batch(tasks);
        match local {
            Some((revision, cached)) => Action::Load {
                revision,
                cached,
                task,
            },
            None => Action::Task(task),
        }
    }

    pub(super) fn source_for(&mut self, id: Environment, revision: u64) -> Option<&mut Source> {
        if !self.presence.is_open() {
            return None;
        }
        self.sources
            .get_mut(&id)
            .filter(|source| source.revision == revision)
    }
}
