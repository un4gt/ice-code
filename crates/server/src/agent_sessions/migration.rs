use super::{build_history_runs, existing, imported_thread_id, model_for, project_in, unsupported};
use crate::{local::Session, orchestration::transfer::portable_context};
use ice::{
    client::{
        ImportedSession, MigrationPreview, MigrationProbe, MigrationTarget, SessionMigration,
    },
    orchestration::{ContextTransfer, Thread, ThreadImportSource, TurnOptions, Workspace},
    provider::ProviderDriver,
};
use ice_session::{validate, validate_probe};
use std::{io, sync::Arc};
use uuid::Uuid;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

impl Session {
    fn migration_source(
        &self,
        thread_id: &str,
        expected_last_run_id: Uuid,
    ) -> io::Result<(Arc<Thread>, ProviderDriver)> {
        let thread = self.0.read(|ws| {
            let thread = ws
                .threads
                .get(thread_id)
                .filter(|t| {
                    !t.is_side_chat() && !t.is_subagent() && t.metadata.archived_at.is_none()
                })
                .ok_or_else(|| invalid("Choose an unarchived main conversation to transfer."))?;
            thread.ensure_native_writable()?;
            project_in(ws, &thread.project_id)?;
            Ok::<_, io::Error>(Arc::clone(thread))
        })??;
        if !ice_session::matches_head(&thread, expected_last_run_id) {
            return Err(invalid(
                "The conversation changed or has queued messages. Review it before transferring.",
            ));
        }
        // The instance registry is loaded synchronously. Reading saved history
        // does not require the provider to be running or its models to be probed.
        let driver = self
            .0
            .catalog
            .borrow()
            .get(&thread.model.instance_id)
            .map(|c| c.driver)
            .filter(|driver| driver.supports_session_migration())
            .ok_or_else(unsupported)?;
        Ok((thread, driver))
    }

    pub async fn migration_ready(&self, probe: MigrationProbe) -> io::Result<bool> {
        validate_probe(&probe)?;
        if probe.environment_id != self.environment().id {
            return Err(invalid(
                "The source environment changed. Start the transfer again.",
            ));
        }
        let (thread, driver) = self.migration_source(&probe.thread_id, probe.last_run_id)?;
        if thread.model != probe.model || driver != probe.driver {
            return Err(invalid(
                "The source model or provider changed. Review the conversation again.",
            ));
        }
        Ok(thread.can_edit_history())
    }

    pub async fn prepare_migration(
        &self,
        thread_id: &str,
        expected_last_run_id: Uuid,
    ) -> io::Result<SessionMigration> {
        let (thread, driver) = self.migration_source(thread_id, expected_last_run_id)?;
        let environment_id = self.environment().id;
        tokio::task::spawn_blocking(move || {
            ice_session::prepare(&thread, environment_id, expected_last_run_id, driver)
        })
        .await
        .map_err(io::Error::other)?
    }

    pub async fn preflight_migration(
        &self,
        project_id: &str,
        probe: MigrationProbe,
    ) -> io::Result<MigrationPreview> {
        validate_probe(&probe)?;
        let session = self.clone();
        let project_id = project_id.to_owned();
        tokio::task::spawn_blocking(move || session.preview_migration(&project_id, &probe))
            .await
            .map_err(io::Error::other)?
    }

    fn preview_migration(
        &self,
        project_id: &str,
        probe: &MigrationProbe,
    ) -> io::Result<MigrationPreview> {
        if probe.environment_id == self.environment().id {
            return Err(invalid("Choose a project in a different environment."));
        }
        let preview = self
            .0
            .read(|ws| self.resolve_migration(ws, project_id, probe))??;
        if preview.existing.is_none() {
            let root = &preview.target.project_root;
            let folder = ice::workspace::open_directory(root, root, false).map_err(|_| {
                invalid("The destination folder is unavailable. Reopen the project.")
            })?;
            if &folder != root {
                return Err(invalid(
                    "The destination folder changed. Reopen the project.",
                ));
            }
        }
        Ok(preview)
    }

    fn resolve_migration(
        &self,
        ws: &Workspace,
        project_id: &str,
        probe: &MigrationProbe,
    ) -> io::Result<MigrationPreview> {
        let project = project_in(ws, project_id)?;
        let source = import_source(probe);
        let id = imported_thread_id(&source);
        // A dropped acknowledgement must be recoverable even after the user
        // changed the imported conversation or removed the original provider.
        let (model, existing) = if let Some(thread) = ws.threads.get(&id) {
            if thread.project_id != project_id
                || thread.metadata.imported_from.as_ref() != Some(&source)
            {
                return Err(invalid(
                    "This transfer already belongs to another destination.",
                ));
            }
            (thread.model.clone(), Some(existing(thread)))
        } else {
            let model = {
                let catalogs = self.0.catalog.borrow();
                let catalog = catalogs.get(&probe.model.instance_id).ok_or_else(|| {
                    invalid("The destination needs the same built-in provider instance.")
                })?;
                if catalog.driver != probe.driver {
                    return Err(invalid(
                        "The destination instance uses a different provider driver.",
                    ));
                }
                if catalog.enabled_for(Some(project_id))
                    && !catalog.available
                    && catalog.error.is_none()
                {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "The destination is still checking its provider. Retry shortly.",
                    ));
                }
                model_for(catalog, Some(&probe.model.model), project)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?
            };
            self.0
                .validate_model(&model, Some(project_id))
                .map_err(|error| {
                    if error.kind() == io::ErrorKind::Other {
                        io::Error::new(io::ErrorKind::InvalidInput, error)
                    } else {
                        error
                    }
                })?;
            (model, None)
        };
        Ok(MigrationPreview {
            target: MigrationTarget {
                environment_id: self.environment().id,
                project_id: project_id.to_owned(),
                project_root: project.root.clone(),
                model,
                driver: probe.driver,
            },
            existing,
        })
    }

    pub async fn accept_migration(
        &self,
        project_id: &str,
        migration: SessionMigration,
    ) -> io::Result<ImportedSession> {
        self.receive_migration(project_id, migration, None).await
    }

    pub async fn accept_checked_migration(
        &self,
        project_id: &str,
        migration: SessionMigration,
        expected_target: MigrationTarget,
    ) -> io::Result<ImportedSession> {
        self.receive_migration(project_id, migration, Some(expected_target))
            .await
    }

    pub(crate) async fn receive_migration(
        &self,
        project_id: &str,
        migration: SessionMigration,
        expected_target: Option<MigrationTarget>,
    ) -> io::Result<ImportedSession> {
        let project_id = project_id.to_owned();
        let session = self.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(target) = &expected_target
                && (target.environment_id != session.environment().id || target.project_id != project_id)
            {
                return Err(invalid(
                    "The destination environment or project changed. Review it before transferring.",
                ));
            }
            let probe = validate(&migration)?;
            let preview = session.preview_migration(&project_id, &probe)?;
            if let Some(existing) = preview.existing {
                return Ok(existing);
            }
            let (result, _) = session.0.edit(|ws| {
                // Recheck the source key and selection under the same lock as
                // creation. A concurrent retry may already have committed.
                let current = session.resolve_migration(ws, &project_id, &probe)?;
                if let Some(existing) = current.existing {
                    return Ok(existing);
                }
                if current.target != preview.target
                    || expected_target.as_ref().is_some_and(|expected| expected != &current.target)
                {
                    return Err(invalid(
                        "The destination project or model changed. Review it before transferring.",
                    ));
                }
                insert_migration(ws, import_source(&probe), current.target, migration)
            })?;
            Ok(result)
        })
        .await
        .map_err(io::Error::other)?
    }
}

fn insert_migration(
    ws: &mut Workspace,
    source: ThreadImportSource,
    target: MigrationTarget,
    migration: SessionMigration,
) -> io::Result<ImportedSession> {
    let id = imported_thread_id(&source);
    let options = TurnOptions {
        permissions: Some(migration.driver.default_permission()),
        ..Default::default()
    };
    let runs = build_history_runs(&migration.messages, &target.model, &options, &id);
    ws.open_thread(id.clone(), target.project_id, migration.title, target.model)?;
    let thread = ws.thread_mut(&id)?;
    thread.metadata.pinned_at = migration.metadata.pinned_at;
    thread.metadata.pin_order_key = migration.metadata.pin_order_key;
    thread.metadata.active_order_key = migration.metadata.active_order_key;
    thread.metadata.settled_at = migration.metadata.settled_at;
    thread.metadata.activated_at = migration.metadata.activated_at;
    thread.metadata.model_options = Some(options);
    thread.metadata.inherited_runs = runs.len();
    thread.metadata.imported_from = Some(source);
    thread.runs = runs;
    let context = portable_context(thread, &thread.runs);
    ws.context_transfers.push(ContextTransfer {
        id: Uuid::new_v4(),
        source_thread: migration.thread_id,
        target_thread: id.clone(),
        status: "resolved_portable".to_owned(),
        context: Some(context),
    });
    Ok(ImportedSession {
        thread_id: id,
        already_imported: false,
        omitted: 0,
    })
}

fn import_source(probe: &MigrationProbe) -> ThreadImportSource {
    ThreadImportSource {
        environment_id: probe.environment_id.to_string(),
        thread_id: probe.thread_id.clone(),
        handoff_id: format!("migration:{}", probe.last_run_id),
    }
}
