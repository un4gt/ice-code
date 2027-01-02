//! On-demand discovery in the environment that owns the provider and the project.
use crate::{
    local::{Session, repository},
    mcp::worktrees,
    orchestration::Orchestration,
    provider::registry::{self, ProviderInstanceConfig},
};
use futures_util::{StreamExt, stream};
use ice::{
    client::{AgentCandidate, AgentScan, ImportedSession},
    orchestration::{ModelSelection, Project, Thread, TurnOptions, Workspace, timestamp},
    provider::{ProviderCatalog, ProviderDriver},
};
use ice_session::MAX_HISTORY_BYTES;
use std::{
    collections::VecDeque,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;

mod antigravity;
mod claude;
mod codex;
mod history;
mod jsonl;
mod migration;
mod opencode;
mod pi;
mod service;
#[cfg(test)]
mod tests;

pub(crate) use claude::subagent as claude_subagent;
pub(crate) use history::{append_native_turns, build_history_runs, imported_thread_id};

const MAX_SESSIONS: usize = 100;
const MAX_TURNS: usize = 100;
const MAX_CHECKOUTS: usize = 8;
pub(crate) const MIGRATION_REQUEST_BYTES: usize = MAX_HISTORY_BYTES + 4096;

struct Source<'a> {
    service: &'a Orchestration,
    project_id: &'a str,
    instance: &'a str,
    config: &'a ProviderInstanceConfig,
    root: &'a Path,
    userdata: &'a Path,
}

struct Candidate {
    id: String,
    title: String,
    updated_at: String,
}

struct History {
    native_id: String,
    model: Option<String>,
    turns: Vec<HistoryTurn>,
    omitted: usize,
}

struct HistoryTurn {
    id: Option<String>,
    prompt: String,
    response: String,
    created_at: String,
}

impl Source<'_> {
    async fn scan(&self, roots: &[PathBuf]) -> io::Result<Vec<(PathBuf, Candidate)>> {
        let entries = match self.config.driver {
            ProviderDriver::Codex => return codex::scan(self, roots).await,
            ProviderDriver::Claude => return claude::scan(self, roots).await,
            ProviderDriver::Pi => return pi::scan(self, roots).await,
            ProviderDriver::OpenCode => opencode::scan(self).await,
            ProviderDriver::Antigravity => antigravity::scan(self).await,
            _ => Err(unsupported()),
        }?;
        Ok(entries
            .into_iter()
            .map(|candidate| (self.root.to_owned(), candidate))
            .collect())
    }

    async fn read(&self, id: &str) -> io::Result<History> {
        match self.config.driver {
            ProviderDriver::Codex => codex::read(self, id).await,
            ProviderDriver::Claude => claude::read(self, id).await,
            ProviderDriver::Pi => pi::read(self, id).await,
            ProviderDriver::OpenCode => opencode::read(self, id).await,
            ProviderDriver::Antigravity => antigravity::read(self, id).await,
            _ => Err(unsupported()),
        }
    }
}

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "This provider cannot import a native session.",
    )
}

/// Each confirmation references a short-lived server selection, never a caller-selected
/// provider path or session ID. A scan stores metadata only, not the conversation.
#[derive(Default)]
pub(crate) struct Selections(Mutex<VecDeque<Selection>>);

#[derive(Clone)]
struct Selection {
    key: String,
    scanned: Instant,
    project: String,
    project_root: PathBuf,
    cwd: PathBuf,
    instance: String,
    config: Arc<ProviderInstanceConfig>,
    native: String,
    title: String,
    updated_at: String,
}

impl Selections {
    fn remember(&self, entries: Vec<Selection>) -> io::Result<()> {
        let mut cache = self
            .0
            .lock()
            .map_err(|_| io::Error::other("Session list unavailable."))?;
        cache.extend(entries);
        while cache.len() > 10 * MAX_SESSIONS {
            cache.pop_front();
        }
        Ok(())
    }

    fn get(&self, project: &str, key: &str) -> io::Result<Selection> {
        let cache = self
            .0
            .lock()
            .map_err(|_| io::Error::other("Session list unavailable."))?;
        cache
            .iter()
            .find(|item| {
                item.key == key
                    && item.project == project
                    && item.scanned.elapsed() < Duration::from_secs(900)
            })
            .cloned()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "The selection is missing or expired. Scan this project again.",
                )
            })
    }
}

fn project_in<'a>(ws: &'a Workspace, id: &str) -> io::Result<&'a Project> {
    ws.projects
        .get(id)
        .filter(|project| project.archived_at.is_none())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Open an existing, unarchived project first.",
            )
        })
}

fn project_roots(root: &Path) -> io::Result<Vec<PathBuf>> {
    let root = ice::workspace::open_directory(root, root, false)?;
    let mut roots = vec![root.clone()];
    if root.join(".git").exists() {
        let checkouts = match worktrees::worktree_paths(&root) {
            Ok(paths) => paths,
            Err(error) => {
                tracing::warn!(kind=?error.kind(), "could not enumerate linked worktrees for session import");
                return Ok(roots);
            }
        };
        for (path, _) in checkouts {
            if let Ok(cwd) = ice::workspace::open_directory(&path, &root, false)
                && !roots.contains(&cwd)
            {
                roots.push(cwd);
            }
            if roots.len() > MAX_CHECKOUTS {
                break;
            }
        }
    }
    Ok(roots)
}

fn linked<'a>(ws: &'a Workspace, item: &Selection) -> Option<&'a Thread> {
    // Prefer a live binding if an older build already created a second copy.
    if let Some(thread) = ws.threads.summaries().find(|t| {
        t.model.instance_id == item.instance && t.native_id.as_deref() == Some(&item.native)
    }) {
        return Some(thread);
    }
    // Threads with inherited runs retain the prefix in directory summaries.
    ws.threads.summaries().map(Arc::as_ref).find(|thread| {
        thread
            .metadata
            .native_import
            .as_ref()
            .is_some_and(|import| import.driver == item.config.driver)
            && thread.native_import_source() == Some((&item.instance, &item.native))
    })
}

fn model_for(
    catalog: &ProviderCatalog,
    requested: Option<&str>,
    project: &Project,
) -> io::Result<ModelSelection> {
    let preferred = project
        .default_model
        .as_ref()
        .filter(|m| m.instance_id == catalog.instance_id);
    let model = requested
        .into_iter()
        .chain(preferred.map(|m| m.model.as_str()))
        .find_map(|slug| catalog.models.iter().find(|m| m.matches_slug(slug)))
        .or_else(|| catalog.models.iter().find(|m| m.is_default))
        .or_else(|| catalog.models.first())
        .ok_or_else(|| {
            io::Error::other(format!(
                "{} has no selectable model. Refresh the provider and try again.",
                catalog.display_name
            ))
        })?;
    Ok(ModelSelection {
        instance_id: catalog.instance_id.clone(),
        model: model.slug.clone(),
    })
}

impl Session {
    pub async fn scan_agent_sessions(&self, project_id: &str) -> io::Result<AgentScan> {
        let root = self
            .0
            .read(|ws| project_in(ws, project_id).map(|p| p.root.clone()))??;
        let project_root = root.clone();
        let mut roots = tokio::task::spawn_blocking(move || project_roots(&root))
            .await
            .map_err(io::Error::other)??;
        let mut warnings = vec![];
        if roots.len() > MAX_CHECKOUTS {
            warnings.push(format!(
                "Scanned the first {MAX_CHECKOUTS} project checkouts."
            ));
            roots.truncate(MAX_CHECKOUTS);
        }
        let mut sources = Vec::new();
        let roots = Arc::new(roots);
        let instances = registry::instances(&self.0.config)?;
        for (instance, config) in instances {
            if !config.driver.supports_session_migration()
                || (config.driver == ProviderDriver::Codex
                    && instance != crate::orchestration::CODEX_INSTANCE)
                || !self
                    .0
                    .catalog
                    .borrow()
                    .get(&instance)
                    .is_some_and(|c| c.driver == config.driver && c.enabled_for(Some(project_id)))
            {
                continue;
            }
            let config = Arc::new(config);
            for cwd in roots.iter() {
                sources.push((
                    instance.clone(),
                    Arc::clone(&config),
                    cwd.clone(),
                    Arc::clone(&roots),
                ));
                if matches!(
                    config.driver,
                    ProviderDriver::Pi | ProviderDriver::Claude | ProviderDriver::Codex
                ) {
                    break;
                }
            }
        }
        let mut scans = stream::iter(sources)
            .map(|(instance, config, cwd, roots)| async move {
                let source = Source {
                    service: &self.0,
                    project_id,
                    instance: &instance,
                    config: &config,
                    root: &cwd,
                    userdata: self.0.userdata(),
                };
                let result = source.scan(&roots).await;
                (instance, config, result)
            })
            .buffer_unordered(3);
        let mut items = Vec::new();
        while let Some((instance, config, result)) = scans.next().await {
            let candidates = match result {
                Ok(list) => list,
                Err(error) => {
                    tracing::warn!(driver=?config.driver,kind=?error.kind(),"could not list native sessions");
                    let warning = format!("{instance} · {error}");
                    if !warnings.contains(&warning) {
                        warnings.push(warning);
                    }
                    continue;
                }
            };
            for (cwd, candidate) in candidates.into_iter().take(MAX_SESSIONS) {
                let title: String = candidate
                    .title
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(240)
                    .collect();
                items.push(Selection {
                    key: Uuid::new_v4().to_string(),
                    scanned: Instant::now(),
                    project: project_id.to_owned(),
                    project_root: project_root.clone(),
                    cwd,
                    instance: instance.clone(),
                    config: Arc::clone(&config),
                    native: candidate.id,
                    title: if title.is_empty() {
                        config.driver.label().to_owned()
                    } else {
                        title
                    },
                    updated_at: candidate.updated_at,
                });
            }
        }
        items.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.native.cmp(&b.native))
        });
        if items.len() > MAX_SESSIONS {
            warnings.push(format!("Showing the {MAX_SESSIONS} most recent sessions."));
            items.truncate(MAX_SESSIONS);
        }
        let candidates = self.0.read(|ws| {
            items
                .iter()
                .map(|item| AgentCandidate {
                    id: item.key.clone(),
                    instance_id: item.instance.clone(),
                    cwd: item.cwd.clone(),
                    title: item.title.clone(),
                    updated_at: item.updated_at.clone(),
                    thread_id: linked(ws, item).map(|t| t.id.clone()),
                })
                .collect()
        })?;
        self.0.session_candidates.remember(items)?;
        Ok(AgentScan {
            candidates,
            warnings,
            scanned_at: timestamp(),
        })
    }

    pub async fn import_agent_session(
        &self,
        project_id: &str,
        candidate_id: &str,
    ) -> io::Result<ImportedSession> {
        let item = self.0.session_candidates.get(project_id, candidate_id)?;
        let previous = self.0.read(|ws| {
            item.check_project(ws)?;
            Ok::<_, io::Error>(linked(ws, &item).map(existing))
        })??;
        if let Some(result) = previous {
            return Ok(result);
        }
        let branch = item.check_directory().await?;
        self.check_instance(&item)?;
        let source = Source {
            service: &self.0,
            project_id,
            instance: &item.instance,
            config: &item.config,
            root: &item.cwd,
            userdata: self.0.userdata(),
        };
        let history = source.read(&item.native).await?;
        if history.native_id != item.native
            || history.turns.is_empty()
            || history.turns.len() > MAX_TURNS
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The original conversation could not be verified or contains no visible turns. Scan again.",
            ));
        }
        if history
            .turns
            .iter()
            .map(|t| t.prompt.len() + t.response.len())
            .sum::<usize>()
            > MAX_HISTORY_BYTES
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The visible history exceeds the 4 MiB import limit.",
            ));
        }
        if branch != item.check_directory().await? {
            return Err(io::Error::other(
                "The checkout changed. Scan the project again.",
            ));
        }
        self.check_instance(&item)?;
        let (result, _) = self.0.edit(|ws| {
            let project = item.check_project(ws)?;
            if let Some(thread) = linked(ws, &item) {
                return Ok(existing(thread));
            }
            let model = {
                let catalogs = self.0.catalog.borrow();
                let catalog = catalogs
                    .get(&item.instance)
                    .filter(|c| c.driver == item.config.driver)
                    .ok_or_else(unsupported)?;
                model_for(catalog, history.model.as_deref(), project)?
            };
            self.0.validate_model(&model, Some(project_id))?;
            let options = TurnOptions {
                permissions: Some(item.config.driver.default_permission()),
                ..Default::default()
            };
            let id = Uuid::new_v4().to_string();
            let runs =
                history::native_runs(history.turns, &model, &options, &id, &history.native_id);
            ws.open_thread(id.clone(), project_id.to_owned(), item.title, model)?;
            let thread = ws.thread_mut(&id)?;
            thread.native_id = Some(history.native_id);
            thread.metadata.native_import = Some(ice::orchestration::NativeImport {
                driver: item.config.driver,
                omitted: history.omitted,
            });
            thread.branch = branch;
            if item.cwd != item.project_root {
                thread.metadata.worktree_path = Some(item.cwd);
            }
            thread.metadata.model_options = Some(options);
            thread.metadata.inherited_runs = runs.len();
            if let Some(first) = runs.first() {
                thread.created_at.clone_from(&first.requested_at);
            }
            thread.updated_at = item.updated_at;
            thread.runs = runs;
            Ok(ImportedSession {
                thread_id: id,
                already_imported: false,
                omitted: history.omitted,
            })
        })?;
        Ok(result)
    }

    fn check_instance(&self, item: &Selection) -> io::Result<()> {
        if !registry::instances(&self.0.config)?
            .get(&item.instance)
            .is_some_and(|c| c.same_launch(&item.config))
            || !self
                .0
                .catalog
                .borrow()
                .get(&item.instance)
                .is_some_and(|c| {
                    c.driver == item.config.driver && c.enabled_for(Some(&item.project))
                })
        {
            return Err(io::Error::other(
                "The provider configuration changed. Scan this project again.",
            ));
        }
        Ok(())
    }
}

impl Selection {
    fn check_project<'a>(&self, ws: &'a Workspace) -> io::Result<&'a Project> {
        let project = project_in(ws, &self.project)?;
        if project.root != self.project_root {
            return Err(io::Error::other("The project folder changed. Scan again."));
        }
        Ok(project)
    }

    async fn check_directory(&self) -> io::Result<Option<String>> {
        let root = self.project_root.clone();
        let cwd = self.cwd.clone();
        tokio::task::spawn_blocking(move || {
            if !project_roots(&root)?.contains(&cwd) {
                return Err(io::Error::other(
                    "This checkout no longer belongs to the selected project.",
                ));
            }
            Ok(repository::current_branch(&cwd))
        })
        .await
        .map_err(io::Error::other)?
    }
}

fn existing(thread: &Thread) -> ImportedSession {
    ImportedSession {
        thread_id: thread.id.clone(),
        already_imported: true,
        omitted: thread
            .metadata
            .native_import
            .as_ref()
            .map_or(0, |import| import.omitted),
    }
}
