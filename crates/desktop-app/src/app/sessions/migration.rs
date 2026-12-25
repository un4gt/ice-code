//! Persist only the user's confirmed choice. A retry always uses fresh handles
//! and the original turn, never a stored transcript, cookie, or connection index.
use super::{Backend, Desktop, Endpoint, Event as SessionEvent, Message, Operation, Phase, i18n};
use ice::client::{ImportedSession, MigrationPreview, MigrationProbe, MigrationTarget};
use iced::{Element, Subscription, Task};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use uuid::Uuid;

#[cfg(test)]
mod tests;
mod transfer;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::app) struct Intent {
    probe: MigrationProbe,
    target: MigrationTarget,
}

#[derive(Debug, Clone)]
pub(in crate::app) enum Event {
    Stored(Uuid, Result<Box<Intent>, String>),
    Tick,
    Progress(Uuid, Progress),
    Cancel(Uuid),
    Removed(Uuid, bool),
}

#[derive(Debug, Clone)]
pub(in crate::app) enum Progress {
    Waiting,
    Ready,
    Retry,
    Finished(Result<ImportedSession, String>),
}

fn event(value: Event) -> Message {
    Message::Sessions(SessionEvent::Migration(value))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Waiting,
    CheckingTurn,
    Reconnecting,
    Sending,
    Removing,
    Cancelling,
    CleanupFailed,
}

struct Pending {
    intent: Box<Intent>,
    stage: Stage,
    next: Instant,
    retries: u32,
}

impl Pending {
    fn new(intent: Box<Intent>) -> Self {
        Self {
            intent,
            stage: Stage::Reconnecting,
            next: Instant::now(),
            retries: 0,
        }
    }

    fn cancellable(&self) -> bool {
        matches!(
            self.stage,
            Stage::Waiting | Stage::CheckingTurn | Stage::Reconnecting | Stage::CleanupFailed
        )
    }
}

pub(in crate::app) struct Migrations {
    directory: PathBuf,
    pending: BTreeMap<Uuid, Pending>,
}

impl Migrations {
    pub(in crate::app) fn load(userdata: &Path) -> Self {
        let directory = userdata.join("pending-migrations");
        let mut pending = BTreeMap::new();
        match fs::read_dir(&directory) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().is_none_or(|ext| ext != "json") {
                        continue;
                    }
                    let Some(id) = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .and_then(|stem| Uuid::parse_str(stem).ok())
                    else {
                        continue;
                    };
                    if path != directory.join(format!("{id}.json"))
                        || !entry.file_type().is_ok_and(|ty| ty.is_file())
                    {
                        continue;
                    }
                    match fs::File::open(path).and_then(|file| {
                        serde_json::from_reader::<_, Box<Intent>>(file).map_err(io::Error::from)
                    }) {
                        Ok(intent) => {
                            pending.insert(id, Pending::new(intent));
                        }
                        Err(error) => {
                            tracing::warn!(%id, kind = ?error.kind(), "cannot restore pending migration")
                        }
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(kind = ?error.kind(), "cannot enumerate pending migrations")
            }
        }
        Self { directory, pending }
    }

    pub(super) fn contains(&self, probe: &MigrationProbe) -> bool {
        self.pending.values().any(|job| {
            job.intent.probe.environment_id == probe.environment_id
                && job.intent.probe.thread_id == probe.thread_id
        })
    }

    fn file(&self, id: Uuid) -> PathBuf {
        self.directory.join(format!("{id}.json"))
    }

    pub(super) fn save(
        &self,
        id: Uuid,
        probe: &MigrationProbe,
        target: &MigrationTarget,
    ) -> Task<Message> {
        let intent = Box::new(Intent {
            probe: probe.clone(),
            target: target.clone(),
        });
        let path = self.file(id);
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    store(&path, &intent)?;
                    Ok::<_, io::Error>(intent)
                })
                .await
                .map_err(io::Error::other)
                .and_then(|result| result)
                .map_err(|error| {
                    tracing::warn!(%id, kind=?error.kind(), "could not store migration");
                    i18n::workbench().migration_storage.to_owned()
                })
            },
            move |result| event(Event::Stored(id, result)),
        )
    }

    fn remove(&mut self, id: Uuid, stage: Stage) -> Task<Message> {
        if let Some(job) = self.pending.get_mut(&id) {
            job.stage = stage;
        }
        let path = self.file(id);
        Task::perform(
            async move { tokio::fs::remove_file(path).await },
            move |result| {
                event(Event::Removed(
                    id,
                    result.is_ok() || result.is_err_and(|e| e.kind() == io::ErrorKind::NotFound),
                ))
            },
        )
    }

    pub(in crate::app) fn subscription(&self) -> Subscription<Message> {
        if self.pending.is_empty() {
            return Subscription::none();
        }
        iced::time::every(Duration::from_secs(2)).map(|_| event(Event::Tick))
    }

    pub(in crate::app) fn view(&self) -> Option<Element<'_, Message>> {
        use ice_ui::style::{self, ButtonStyle};
        use iced::{
            Center, Fill,
            widget::{column, container, row},
        };
        use shadcn_iced::button::Size;
        let wt = i18n::workbench();
        let mut list = column![].spacing(4);
        for (&id, job) in &self.pending {
            let status = match job.stage {
                Stage::Waiting | Stage::CheckingTurn => wt.migration_waiting,
                Stage::Reconnecting => wt.migration_reconnecting,
                Stage::Sending => wt.migrate_busy,
                Stage::Removing | Stage::Cancelling => continue,
                Stage::CleanupFailed => wt.migration_storage,
            };
            let path = job
                .intent
                .target
                .project_root
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(&job.intent.target.project_id);
            let label = format!("{} · {}", ice_desktop_client::short(path, 24), status);
            let cancel = style::control(wt.migration_cancel, ButtonStyle::Outline)
                .size(Size::Sm)
                .on_press_maybe(job.cancellable().then_some(Event::Cancel(id)));
            let item = row![style::ui_text(label).size(style::text_sm()), cancel]
                .spacing(10)
                .align_y(Center);
            list = list.push(container(item).padding(6).style(container::rounded_box));
        }
        if self.pending.is_empty() {
            return None;
        }
        let overlay: Element<'_, Event> = container(list)
            .padding([48, 16])
            .align_right(Fill)
            .align_top(Fill)
            .into();
        Some(overlay.map(event))
    }
}

fn store(path: &Path, intent: &Intent) -> io::Result<()> {
    let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(&mut file, intent)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path).map_err(|error| error.error)?;
    Ok(())
}

impl Desktop {
    pub(super) fn migration_notice(&mut self, message: &str, failed: bool) {
        let workbench = self
            .settings
            .active_connection()
            .and_then(|id| self.remotes.get_mut(&id))
            .map_or(&mut self.workbench, |remote| &mut remote.workbench);
        workbench.show_migration_notice(message, failed);
    }

    pub(super) fn check_destination(&self) -> Task<Message> {
        let Some(dialog) = &self.sessions else {
            return Task::none();
        };
        let Operation::Migrate { probe, .. } = &dialog.operation else {
            return Task::none();
        };
        let Some(project) = dialog.destination() else {
            return Task::none();
        };
        let request = dialog.request;
        let preview = move |result| Message::Sessions(SessionEvent::Preview(request, result));
        let Some(target) = self.session_backend(project.environment) else {
            return Task::done(preview(Err(i18n::workbench().session_changed.to_owned())));
        };
        if !target.can_migrate_session() {
            return Task::done(preview(Err(i18n::workbench().migration_upgrade.to_owned())));
        }
        let Some(endpoint) = Endpoint::from_backend(target) else {
            return Task::done(preview(Err(i18n::workbench().session_changed.to_owned())));
        };
        let probe = probe.clone();
        let environment = project.environment;
        let root = project.root.clone();
        let project_id = project.id.clone();
        Task::future(async move {
            match endpoint.check(&project_id, probe).await {
                Ok(checked)
                    if checked.target.environment_id == environment
                        && checked.target.project_id == project_id
                        && checked.target.project_root == root =>
                {
                    preview(Ok(Box::new(checked)))
                }
                Ok(_) => preview(Err(i18n::workbench().session_changed.to_owned())),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    // Check the selection token in the UI before requesting another preview.
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    Message::Sessions(SessionEvent::RetryPreview(request))
                }
                Err(error) => preview(Err(error.to_string())),
            }
        })
    }

    fn online_session_backend(&self, id: Uuid) -> Option<&Backend> {
        let generation = self.resolve(id)?;
        if let Some(key) = generation
            && !self.settings.connections().get(&key)?.online
        {
            return None;
        }
        let (_, backend) = self.workspace(generation)?;
        Some(backend)
    }

    fn migration_endpoints(&self, intent: &Intent) -> Result<(Endpoint, Endpoint), Progress> {
        // Reconnect before checking permissions. Offline snapshots have no capabilities.
        let source = self
            .online_session_backend(intent.probe.environment_id)
            .ok_or(Progress::Retry)?;
        let target = self
            .online_session_backend(intent.target.environment_id)
            .ok_or(Progress::Retry)?;
        if source.can_migrate_session()
            && target.can_migrate_session()
            && let Some(source) = Endpoint::from_backend(source)
            && let Some(target) = Endpoint::from_backend(target)
        {
            return Ok((source, target));
        }
        Err(Progress::Finished(Err(i18n::workbench()
            .session_changed
            .to_owned())))
    }

    fn resume_migration(&mut self, id: Uuid) -> Task<Message> {
        let Some(job) = self.migrations.pending.get(&id) else {
            return Task::none();
        };
        if !matches!(job.stage, Stage::Waiting | Stage::Reconnecting) || job.next > Instant::now() {
            return Task::none();
        }
        let endpoints = self.migration_endpoints(&job.intent);
        let Some(job) = self.migrations.pending.get_mut(&id) else {
            return Task::none();
        };
        let waiting = job.stage == Stage::Waiting;
        job.stage = if waiting {
            Stage::CheckingTurn
        } else {
            Stage::Sending
        };
        let (source, destination) = match endpoints {
            Ok(endpoints) => endpoints,
            Err(progress) => return self.migration_progress(id, progress),
        };
        let intent = job.intent.clone();
        Task::perform(
            async move { intent.attempt(source, destination, waiting).await },
            move |result| event(Event::Progress(id, result)),
        )
    }

    fn migration_progress(&mut self, id: Uuid, progress: Progress) -> Task<Message> {
        let Some(job) = self.migrations.pending.get_mut(&id) else {
            return Task::none();
        };
        if !matches!(job.stage, Stage::Sending | Stage::CheckingTurn) {
            return Task::none();
        }
        let foreground = self
            .sessions
            .as_ref()
            .is_some_and(|d| d.request == id && matches!(d.phase, Phase::Saving));
        match progress {
            Progress::Finished(result) => {
                let remove = self.migrations.remove(id, Stage::Removing);
                if foreground {
                    return Task::batch([
                        remove,
                        self.update_sessions(SessionEvent::Saved(id, result)),
                    ]);
                }
                match result {
                    Ok(_) => self.migration_notice(i18n::workbench().migration_done, false),
                    Err(error) => self.migration_notice(&error, true),
                }
                return remove;
            }
            Progress::Ready => {
                job.stage = Stage::Reconnecting;
                job.next = Instant::now();
                return self.resume_migration(id);
            }
            Progress::Waiting => {
                job.stage = Stage::Waiting;
                job.next = Instant::now() + Duration::from_secs(1);
                job.retries = 0;
            }
            Progress::Retry => {
                job.stage = Stage::Reconnecting;
                job.retries = (job.retries + 1).min(5);
                job.next = Instant::now() + Duration::from_secs(1 << job.retries);
            }
        }
        // Do not cover the composer while the user needs to answer a question
        // or approve a tool. Background completion never changes the active thread.
        if foreground {
            self.sessions = None;
        }
        Task::none()
    }

    pub(super) fn update_migrations(&mut self, update: Event) -> Task<Message> {
        match update {
            Event::Stored(id, Ok(intent)) => {
                self.migrations.pending.insert(id, Pending::new(intent));
                self.resume_migration(id)
            }
            Event::Stored(id, Err(error)) => {
                self.update_sessions(SessionEvent::Saved(id, Err(error)))
            }
            Event::Tick => {
                let ids: Vec<_> = self.migrations.pending.keys().copied().collect();
                Task::batch(ids.into_iter().map(|id| self.resume_migration(id)))
            }
            Event::Progress(id, result) => self.migration_progress(id, result),
            Event::Cancel(id) => {
                if self
                    .migrations
                    .pending
                    .get(&id)
                    .is_some_and(Pending::cancellable)
                {
                    return self.migrations.remove(id, Stage::Cancelling);
                }
                Task::none()
            }
            Event::Removed(id, success) => {
                if !success {
                    if let Some(job) = self.migrations.pending.get_mut(&id) {
                        job.stage = Stage::CleanupFailed;
                    }
                    self.migration_notice(i18n::workbench().migration_storage, true);
                } else if self
                    .migrations
                    .pending
                    .remove(&id)
                    .is_some_and(|job| job.stage == Stage::Cancelling)
                {
                    self.migration_notice(i18n::workbench().migration_cancelled, false);
                }
                Task::none()
            }
        }
    }
}
