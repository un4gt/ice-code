use std::{io, sync::Arc};

use ice::orchestration::{
    ContextTransfer, PermissionMode, Run, Thread, TurnOptions, Workspace, timestamp,
};
use serde_json::json;
use uuid::Uuid;

use super::Orchestration;

impl Orchestration {
    pub(crate) fn prepare_antigravity_switch(
        &self,
        workspace: &mut Workspace,
        id: &str,
        model: &ice::orchestration::ModelSelection,
    ) -> io::Result<()> {
        let thread = workspace.thread_mut(id)?;
        if thread.model.instance_id == model.instance_id || thread.native_id.is_none() {
            return Ok(());
        }
        let catalogs = self.catalog.borrow();
        if ![&thread.model.instance_id, &model.instance_id]
            .into_iter()
            .all(|instance| {
                catalogs
                    .get(instance)
                    .is_some_and(|c| c.driver == crate::local::ProviderDriver::Antigravity)
            })
        {
            return Ok(());
        }
        if thread.runs.last().is_some_and(|r| r.status.is_active()) {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Stop the active turn before switching instances",
            ));
        }
        let context = portable_context(thread, &thread.runs);
        thread.native_id = None;
        thread.subagents.clear();
        workspace.context_transfers.push(ContextTransfer {
            id: Uuid::new_v4(),
            source_thread: id.into(),
            target_thread: id.into(),
            status: "resolved_portable".into(),
            context: Some(context),
        });
        Ok(())
    }

    pub(crate) async fn fork_thread(
        self: &Arc<Self>,
        source_id: &str,
        run_id: Option<Uuid>,
        title: Option<String>,
        created_by_agent: bool,
        authorize: impl Fn(&Workspace) -> io::Result<()>,
    ) -> io::Result<(String, u64)> {
        let (source, cwd) = self.read(|workspace| {
            authorize(workspace)?;
            let source = source_thread(workspace, source_id)?;
            let project = workspace.projects.get(&source.project_id).ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "The source project was not found.")
            })?;
            let cwd = source
                .metadata
                .worktree_path
                .as_ref()
                .unwrap_or(&project.root);
            Ok::<_, io::Error>((source.clone(), cwd.clone()))
        })??;
        let snapshot = stable_runs(&source, run_id)?;
        let target = Uuid::new_v4().to_string();
        let title = title.unwrap_or_else(|| format!("Fork of {}", source.title));
        let title = title.trim();
        if title.is_empty() || title.encode_utf16().count() > 512 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "title must be nonempty and at most 512 characters",
            ));
        }
        let options = thread_options(&source);
        let antigravity = self
            .catalog
            .borrow()
            .get(&source.model.instance_id)
            .is_some_and(|c| c.driver == crate::local::ProviderDriver::Antigravity);
        let native = if !antigravity
            && let Some(run) = snapshot.last()
            && let (Some(native), Some(turn)) = (
                run.provider_thread_id
                    .as_deref()
                    .or(source.native_id.as_deref()),
                run.provider_turn_id.as_deref(),
            ) {
            let grant = self.mcp_credential(&target, Uuid::new_v4(), &options)?;
            let mut provider = self.codex_for_project(&source.project_id).await?;
            provider.enable_ice_tools(
                grant.url(),
                grant.authorization(),
                crate::mcp::instructions(),
            );
            let result = provider
                .fork_thread(native, turn, &cwd, &source.model.model)
                .await;
            let _ = provider.shutdown().await;
            Some(result?)
        } else {
            None
        };
        let payload =
            (native.is_none() && !snapshot.is_empty()).then(|| portable_context(&source, snapshot));
        let status = if native.is_some() {
            "resolved_native"
        } else {
            "resolved_portable"
        };
        let (_, sequence) = self.edit(|workspace| {
            authorize(workspace)?;
            source_thread(workspace, source_id)?;
            workspace.open_thread(
                target.clone(),
                source.project_id.clone(),
                title.to_owned(),
                source.model.clone(),
            )?;
            let thread = workspace.thread_mut(&target)?;
            thread.native_id = native;
            thread.branch.clone_from(&source.branch);
            thread
                .metadata
                .worktree_path
                .clone_from(&source.metadata.worktree_path);
            thread.metadata.parent_thread = Some(source_id.to_owned());
            thread.metadata.inherited_runs = snapshot.len();
            thread.metadata.created_by_agent = created_by_agent;
            thread.metadata.model_options = Some(options);
            thread.runs = snapshot.to_vec();
            for run in &mut thread.runs {
                run.output_schema = None;
            }
            thread.updated_at = timestamp();
            workspace.context_transfers.push(ContextTransfer {
                id: Uuid::new_v4(),
                source_thread: source_id.to_owned(),
                target_thread: target.clone(),
                status: status.into(),
                context: payload,
            });
            Ok(())
        })?;
        Ok((target, sequence))
    }
}

fn source_thread<'a>(workspace: &'a Workspace, id: &str) -> io::Result<&'a Thread> {
    workspace
        .threads
        .get(id)
        .filter(|thread| !thread.is_side_chat())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "The thread was not found."))
}

pub(crate) fn stable_runs(thread: &Thread, run_id: Option<Uuid>) -> io::Result<&[Run]> {
    let last = match run_id {
        Some(id) => Some(
            thread
                .runs
                .iter()
                .position(|run| run.id == id && !run.status.is_active())
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Choose a stable run from the source thread.",
                    )
                })?,
        ),
        None => thread.runs.iter().rposition(|run| !run.status.is_active()),
    };
    Ok(&thread.runs[..last.map_or(0, |index| index + 1)])
}

pub(crate) fn thread_permissions(thread: &Thread) -> PermissionMode {
    thread
        .metadata
        .model_options
        .as_ref()
        .and_then(|options| options.permissions)
        .or_else(|| thread.runs.last().and_then(|run| run.options.permissions))
        .unwrap_or(PermissionMode::AutoAcceptEdits)
}

pub(crate) fn thread_options(thread: &Thread) -> TurnOptions {
    let mut options = thread
        .metadata
        .model_options
        .clone()
        .or_else(|| {
            thread
                .runs
                .last()
                .filter(|run| run.model == thread.model)
                .map(|run| run.options.clone())
        })
        .unwrap_or_default();
    options.permissions = Some(thread_permissions(thread));
    options
}

pub(crate) fn portable_context(thread: &Thread, runs: &[Run]) -> String {
    let first = runs.first().filter(|_| runs.len() > 10);
    let items = first.into_iter().chain(runs.iter().rev().take(10).rev()).map(|run| {
        json!({"prompt":run.prompt.chars().take(3_000).collect::<String>(),
            "reply":run.replies.last().map(|reply| reply.text.chars().take(4_000).collect::<String>())})
    }).collect::<Vec<_>>();
    format!(
        "Context from the related Ice Code thread {}:\n{}",
        thread.title,
        json!(items)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestration::CODEX_INSTANCE;
    use ice::orchestration::{ModelSelection, RunStatus};

    #[tokio::test]
    async fn fork_includes_only_the_history_through_the_selected_run() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let service = Orchestration::open(directory.path())?;
        let (selected, _) = service.edit(|workspace| {
            workspace.add_project(
                "project".into(),
                directory.path().into(),
                "Project".into(),
                None,
            )?;
            workspace.open_thread(
                "source".into(),
                "project".into(),
                "Source".into(),
                ModelSelection {
                    instance_id: CODEX_INSTANCE.into(),
                    model: "test".into(),
                },
            )?;
            let thread = workspace.thread_mut("source")?;
            for (id, prompt) in [("first", "First prompt"), ("later", "Later prompt")] {
                thread.begin(id.into(), prompt.into(), None)?;
                let run = thread
                    .runs
                    .last_mut()
                    .ok_or_else(|| io::Error::other("missing run"))?;
                run.update_reply(id.into(), &format!("Answer to {prompt}"), true);
                run.finish(RunStatus::Completed, None);
            }
            thread
                .runs
                .first()
                .map(|run| run.id)
                .ok_or_else(|| io::Error::other("missing source run"))
        })?;

        let (target, _) = service
            .fork_thread("source", Some(selected), None, false, |_| Ok(()))
            .await?;
        let workspace = service.read(Clone::clone)?;
        let thread = source_thread(&workspace, &target)?;
        assert_eq!(thread.metadata.parent_thread.as_deref(), Some("source"));
        assert_eq!(thread.metadata.inherited_runs, 1);
        assert_eq!(
            thread.runs.iter().map(|run| run.id).collect::<Vec<_>>(),
            [selected]
        );
        assert!(!thread.metadata.created_by_agent);
        let context = workspace
            .context_transfers
            .iter()
            .find(|transfer| transfer.target_thread == target)
            .and_then(|transfer| transfer.context.as_deref())
            .ok_or_else(|| io::Error::other("missing portable context"))?;
        assert!(context.contains("First prompt"));
        assert!(!context.contains("Later prompt"));
        assert_eq!(source_thread(&workspace, "source")?.runs.len(), 2);
        service.shutdown().await;
        Ok(())
    }
}
