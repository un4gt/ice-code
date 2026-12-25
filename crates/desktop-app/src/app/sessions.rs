//! The desktop owns both connections. A migration only crosses environments
//! after the user confirms a particular destination project.
use std::{path::PathBuf, time::Duration};

use ice::client::{AgentCandidate, AgentScan, ImportedSession, MigrationPreview, MigrationProbe};
use ice_code_server::local::Session;
use ice_desktop_client::remote::Remote;
use iced::Task;
use uuid::Uuid;

use super::{Backend, Desktop, Message, i18n};

mod migration;
mod view;
pub(super) use migration::Migrations;

enum Endpoint {
    Local(Session),
    Remote(Remote),
}

impl Endpoint {
    fn from_backend(backend: &Backend) -> Option<Self> {
        if let Some(remote) = &backend.remote {
            return Some(Self::Remote(remote.clone()));
        }
        backend.session.clone().map(Self::Local)
    }
}

#[derive(Clone, Debug)]
pub(super) enum Event {
    Scanned(Uuid, Result<AgentScan, String>),
    Search(String),
    Select(usize),
    Preview(Uuid, Result<Box<MigrationPreview>, String>),
    RetryPreview(Uuid),
    Migration(migration::Event),
    Refresh,
    Submit,
    Saved(Uuid, Result<ImportedSession, String>),
    Timeout(Uuid),
    Close,
}

struct Project {
    environment: Uuid,
    id: String,
    root: PathBuf,
    label: String,
}

fn migration_projects<'a>(
    source: Uuid,
    environments: impl Iterator<Item = (ice_desktop_environments::Item, &'a Backend)>,
) -> Vec<Project> {
    let mut destinations = Vec::new();
    for (item, target) in environments {
        if !item.online || item.id == source || !target.can_access_agent_sessions() {
            continue;
        }
        let name = item.full_name();
        for project in target.workspace.projects.values() {
            if project.archived_at.is_some() {
                continue;
            }
            destinations.push(Project {
                environment: item.id,
                id: project.id.clone(),
                root: project.root.clone(),
                label: format!("{} · {}", name, project.title),
            });
        }
    }
    destinations.sort_by(|a, b| a.label.cmp(&b.label).then_with(|| a.root.cmp(&b.root)));
    destinations
}

enum Operation {
    Import {
        project: Project,
        scan: Option<AgentScan>,
    },
    Migrate {
        probe: MigrationProbe,
        waiting: bool,
        destinations: Vec<Project>,
    },
}

enum Phase {
    Scanning,
    Choosing,
    Saving,
    Opening(ImportedSession),
    TimedOut,
}

pub(super) struct Dialog {
    summary: String,
    operation: Operation,
    request: Uuid,
    search: String,
    selected: Option<usize>,
    preview: Option<Box<MigrationPreview>>,
    phase: Phase,
    error: Option<String>,
}

impl Dialog {
    fn select(&mut self, index: Option<usize>) {
        self.selected = index;
        self.error = None;
        if matches!(self.operation, Operation::Migrate { .. }) {
            self.request = Uuid::new_v4();
            self.preview = None;
        }
    }

    fn new(summary: String, operation: Operation) -> Self {
        let phase = match operation {
            Operation::Import { .. } => Phase::Scanning,
            Operation::Migrate { .. } => Phase::Choosing,
        };
        Self {
            summary,
            operation,
            request: Uuid::new_v4(),
            search: String::new(),
            selected: None,
            preview: None,
            phase,
            error: None,
        }
    }

    fn destination(&self) -> Option<&Project> {
        match &self.operation {
            Operation::Import { project, .. } => Some(project),
            Operation::Migrate { destinations, .. } => destinations.get(self.selected?),
        }
    }

    fn candidate(&self) -> Option<&AgentCandidate> {
        let Operation::Import { scan, .. } = &self.operation else {
            return None;
        };
        scan.as_ref()?.candidates.get(self.selected?)
    }

    fn can_submit(&self) -> bool {
        matches!(self.phase, Phase::Choosing)
            && match self.operation {
                Operation::Import { .. } => self.candidate().is_some(),
                Operation::Migrate { .. } => self.destination().is_some() && self.preview.is_some(),
            }
    }

    fn update(&mut self, event: Event) -> Task<Message> {
        match event {
            Event::Scanned(id, result)
                if id == self.request && matches!(self.phase, Phase::Scanning) =>
            {
                self.phase = Phase::Choosing;
                if let Operation::Import { scan, .. } = &mut self.operation {
                    match result {
                        Ok(list) => *scan = Some(list),
                        Err(error) => self.error = Some(error),
                    }
                }
            }
            Event::Select(index) if matches!(self.phase, Phase::Choosing) => {
                self.select(Some(index));
            }
            Event::Preview(id, result)
                if id == self.request && matches!(self.phase, Phase::Choosing) =>
            {
                match result {
                    Ok(preview) => self.preview = Some(preview),
                    Err(error) => self.error = Some(error),
                }
            }
            Event::Search(query) if matches!(self.phase, Phase::Choosing) => {
                self.search = query;
                self.select(None);
            }
            Event::Saved(id, result)
                if id == self.request && matches!(self.phase, Phase::Saving) =>
            {
                match result {
                    Ok(imported) => {
                        self.phase = Phase::Opening(imported);
                        // The command reply can arrive before the target's workspace snapshot.
                        return Task::future(async move {
                            tokio::time::sleep(Duration::from_secs(10)).await;
                            Message::Sessions(Event::Timeout(id))
                        });
                    }
                    Err(error) => {
                        self.phase = Phase::Choosing;
                        self.preview = None;
                        self.error = Some(error);
                    }
                }
            }
            Event::Timeout(id) if id == self.request && matches!(self.phase, Phase::Opening(_)) => {
                self.phase = Phase::TimedOut;
            }
            _ => {}
        }
        Task::none()
    }
}

impl Desktop {
    fn session_backend(&self, environment: Uuid) -> Option<&Backend> {
        let (_, backend) = self.workspace(self.resolve(environment)?)?;
        backend.can_access_agent_sessions().then_some(backend)
    }

    pub(super) fn scan_sessions(&mut self, environment: Uuid, id: String) -> Task<Message> {
        let Some(backend) = self
            .session_backend(environment)
            .filter(|backend| backend.can_import_session())
        else {
            return Task::none();
        };
        let Some(project) = backend.workspace.projects.get(&id) else {
            return Task::none();
        };
        let Some(env) = backend.environment() else {
            return Task::none();
        };
        let Some(endpoint) = Endpoint::from_backend(backend) else {
            return Task::none();
        };
        let project = Project {
            environment,
            id: id.clone(),
            root: project.root.clone(),
            label: format!("{} · {}", env.name, project.title),
        };
        let dialog = Dialog::new(
            format!("{}\n{}", project.label, project.root.display()),
            Operation::Import {
                project,
                scan: None,
            },
        );
        let request = dialog.request;
        self.sessions = Some(dialog);
        Task::perform(
            async move {
                match endpoint {
                    Endpoint::Remote(remote) => remote.scan_agent_sessions(&id).await,
                    Endpoint::Local(session) => session.scan_agent_sessions(&id).await,
                }
                .map_err(|error| error.to_string())
            },
            move |result| Message::Sessions(Event::Scanned(request, result)),
        )
    }

    pub(super) fn choose_destination(
        &mut self,
        source: Uuid,
        thread: String,
        last_run: Uuid,
    ) -> Task<Message> {
        let Some(backend) = self
            .session_backend(source)
            .filter(|b| b.can_migrate_session())
        else {
            return Task::none();
        };
        let Some(env) = backend.environment() else {
            return Task::none();
        };
        let Some(current) = backend.workspace.threads.get(&thread) else {
            return Task::none();
        };
        let Some(run) = current.runs.last().filter(|run| run.id == last_run) else {
            return Task::none();
        };
        let Some(provider) = backend
            .providers
            .as_ref()
            .and_then(|p| p.get(&current.model.instance_id))
        else {
            return Task::none();
        };
        let probe = MigrationProbe {
            environment_id: source,
            thread_id: thread,
            last_run_id: last_run,
            model: current.model.clone(),
            driver: provider.driver,
        };
        if self.migrations.contains(&probe) {
            self.migration_notice(i18n::workbench().migration_duplicate, false);
            return Task::none();
        }
        let destinations = migration_projects(source, self.environment_items());
        self.sessions = Some(Dialog::new(
            format!(
                "{} · {} · {}",
                env.name, current.model.instance_id, current.title
            ),
            Operation::Migrate {
                probe,
                waiting: run.status.is_active(),
                destinations,
            },
        ));
        Task::none()
    }

    pub(super) fn update_sessions(&mut self, event: Event) -> Task<Message> {
        if let Event::Migration(event) = event {
            return self.update_migrations(event);
        }
        let Some(dialog) = self.sessions.as_mut() else {
            return Task::none();
        };
        match event {
            Event::RetryPreview(request)
                if dialog.request == request
                    && matches!(dialog.phase, Phase::Choosing)
                    && dialog.preview.is_none()
                    && dialog.selected.is_some() =>
            {
                return self.check_destination();
            }
            Event::Select(_) if matches!(dialog.phase, Phase::Choosing) => {
                let _ = dialog.update(event);
                return self.check_destination();
            }
            Event::Close if !matches!(dialog.phase, Phase::Saving) => {
                self.sessions = None;
            }
            Event::Refresh if matches!(dialog.phase, Phase::Choosing) => {
                if let Operation::Import { project, .. } = &dialog.operation {
                    let (environment, id) = (project.environment, project.id.clone());
                    return self.scan_sessions(environment, id);
                }
            }
            Event::Submit if dialog.can_submit() => {
                let request = Uuid::new_v4();
                let task = self.save_session(request);
                if let Some(dialog) = &mut self.sessions {
                    if let Some(task) = task {
                        dialog.request = request;
                        dialog.phase = Phase::Saving;
                        dialog.error = None;
                        return task;
                    }
                    dialog.error = Some(i18n::workbench().session_changed.to_owned());
                }
            }
            event => return dialog.update(event),
        }
        Task::none()
    }

    fn save_session(&self, request: Uuid) -> Option<Task<Message>> {
        let dialog = self.sessions.as_ref()?;
        let project = dialog.destination()?;
        let target = self.session_backend(project.environment)?;
        let destination = target.workspace.projects.get(&project.id)?;
        if destination.archived_at.is_some() || destination.root != project.root {
            return None;
        }
        let saved = move |result| Message::Sessions(Event::Saved(request, result));
        match &dialog.operation {
            Operation::Import { .. } => {
                if !target.can_import_session() {
                    return None;
                }
                let candidate = dialog.candidate()?;
                if let Some(thread_id) = &candidate.thread_id {
                    return Some(Task::done(saved(Ok(ImportedSession {
                        thread_id: thread_id.clone(),
                        already_imported: true,
                        omitted: 0,
                    }))));
                }
                let endpoint = Endpoint::from_backend(target)?;
                let project_id = project.id.clone();
                let id = candidate.id.clone();
                Some(Task::perform(
                    async move {
                        match endpoint {
                            Endpoint::Remote(remote) => {
                                remote.import_agent_session(&project_id, &id).await
                            }
                            Endpoint::Local(session) => {
                                session.import_agent_session(&project_id, &id).await
                            }
                        }
                        .map_err(|error| error.to_string())
                    },
                    saved,
                ))
            }
            Operation::Migrate { probe, .. } => {
                let source = self.session_backend(probe.environment_id)?;
                let preview = dialog.preview.as_deref()?;
                if let Some(existing) = &preview.existing {
                    return Some(Task::done(saved(Ok(existing.clone()))));
                }
                let current = source.workspace.threads.get(&probe.thread_id)?;
                if current.runs.last()?.id != probe.last_run_id
                    || current.model != probe.model
                    || current.metadata.archived_at.is_some()
                    || !current.queued.is_empty()
                    || !source.can_migrate_session()
                    || !target.can_migrate_session()
                    || project.environment == probe.environment_id
                    || self.migrations.contains(probe)
                {
                    return None;
                }
                Some(self.migrations.save(request, probe, &preview.target))
            }
        }
    }

    pub(super) fn open_ready_session(&mut self) -> Option<Task<Message>> {
        let dialog = self.sessions.as_ref()?;
        if self.settings.is_open() {
            self.sessions = None;
            return None;
        }
        let Phase::Opening(saved) = &dialog.phase else {
            return None;
        };
        let target = dialog.destination()?;
        let generation = self.resolve(target.environment)?;
        let (_, backend) = self.workspace(generation)?;
        let thread = backend.workspace.threads.get(&saved.thread_id)?;
        backend.workspace.projects.get(&thread.project_id)?;
        // Native sessions may already be linked through another project in the same environment.
        if !(saved.already_imported && matches!(dialog.operation, Operation::Import { .. }))
            && (thread.project_id != target.id
                || backend.workspace.projects.get(&target.id)?.root != target.root)
        {
            return None;
        }
        let id = saved.thread_id.clone();
        let omitted = saved.omitted;
        self.sessions = None;
        let task = self.open_workspace_thread(generation, id);
        if omitted > 0 {
            let workbench = generation
                .and_then(|key| self.remotes.get_mut(&key))
                .map_or(&mut self.workbench, |remote| &mut remote.workbench);
            workbench.show_session_omissions(omitted);
        }
        Some(task)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_replies_cannot_replace_the_current_scan_or_change_a_confirmed_destination() {
        let source = Uuid::new_v4();
        let previous = Uuid::new_v4();
        let mut dialog = Dialog::new(
            String::new(),
            Operation::Import {
                project: Project {
                    environment: source,
                    id: "project".into(),
                    root: "work".into(),
                    label: "Work".into(),
                },
                scan: None,
            },
        );
        let request = dialog.request;

        let _ = dialog.update(Event::Scanned(previous, Err("stale".into())));
        assert!(matches!(dialog.phase, Phase::Scanning));
        assert!(dialog.error.is_none());
        let _ = dialog.update(Event::Scanned(
            request,
            Ok(AgentScan {
                candidates: vec![ice::client::AgentCandidate {
                    id: "candidate".into(),
                    instance_id: "codex".into(),
                    title: "Session".into(),
                    cwd: "work".into(),
                    updated_at: String::new(),
                    thread_id: None,
                }],
                warnings: vec![],
                scanned_at: String::new(),
            }),
        ));
        assert!(matches!(dialog.phase, Phase::Choosing));
        let _ = dialog.update(Event::Select(0));
        assert!(dialog.can_submit());
        let _ = dialog.update(Event::Search("different project".into()));
        assert!(dialog.selected.is_none());
        assert!(!dialog.can_submit());

        let _ = dialog.update(Event::Select(0));
        dialog.phase = Phase::Saving;
        assert!(!dialog.can_submit());
        let _ = dialog.update(Event::Select(1));
        let _ = dialog.update(Event::Saved(previous, Err("stale".into())));
        assert!(matches!(dialog.phase, Phase::Saving));
        assert_eq!(dialog.selected, Some(0));
        let _ = dialog.update(Event::Saved(
            request,
            Ok(ImportedSession {
                thread_id: "thread".into(),
                already_imported: false,
                omitted: 0,
            }),
        ));
        let _ = dialog.update(Event::Timeout(previous));
        assert!(matches!(dialog.phase, Phase::Opening(_)));
        let _ = dialog.update(Event::Timeout(request));
        assert!(matches!(dialog.phase, Phase::TimedOut));
    }
}
