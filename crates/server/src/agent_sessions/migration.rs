use super::{
    MAX_HISTORY_BYTES, build_history_runs, existing, imported_thread_id, model_for, project_in,
    unsupported,
};
use crate::{local::Session, orchestration::transfer::portable_context};
use ice::{
    client::{
        ImportedSession, MigrationMetadata, MigrationPreview, MigrationProbe, MigrationTarget,
        SessionMessage, SessionMigration,
    },
    orchestration::{
        ChatMessage, ContextTransfer, Thread, ThreadImportSource, TurnOptions, Workspace,
    },
    provider::ProviderDriver,
};
use std::{io, sync::Arc};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

const MAX_MESSAGES: usize = 2_000;
const TRANSFER_TOO_LARGE: &str = "The conversation exceeds 2,000 messages or 4 MiB. Fork at an earlier reply and transfer that branch.";

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn validate_probe(m: &MigrationProbe) -> io::Result<()> {
    if !m.driver.supports_session_migration() {
        return Err(unsupported());
    }
    if m.thread_id.trim().is_empty()
        || m.thread_id.len() > 256
        || m.thread_id.contains(['\r', '\n'])
        || m.model.instance_id.trim().is_empty()
        || m.model.instance_id.len() > 256
        || m.model.model.trim().is_empty()
        || m.model.model.len() > 512
    {
        return Err(invalid(
            "The source conversation or provider identity is invalid.",
        ));
    }
    Ok(())
}

fn validate(m: &SessionMigration) -> io::Result<MigrationProbe> {
    let probe = m.probe();
    validate_probe(&probe)?;
    if m.title.trim().is_empty() || m.title.encode_utf16().count() > 512 {
        return Err(invalid(
            "The conversation title must contain 1 to 512 characters.",
        ));
    }
    let metadata = &m.metadata;
    for timestamp in [
        &metadata.pinned_at,
        &metadata.settled_at,
        &metadata.activated_at,
    ]
    .into_iter()
    .flatten()
    {
        if OffsetDateTime::parse(timestamp, &Rfc3339).is_err() {
            return Err(invalid("Invalid sidebar timestamp in the transfer."));
        }
    }
    for key in [&metadata.pin_order_key, &metadata.active_order_key]
        .into_iter()
        .flatten()
    {
        if key.trim().is_empty() || key.len() > 1024 || key.contains(char::is_control) {
            return Err(invalid("Invalid sidebar order key in the transfer."));
        }
    }
    if m.messages.is_empty() {
        return Err(invalid("There are no saved text messages to transfer."));
    }
    // The wire limit also includes metadata, timestamps and JSON escaping.
    if m.messages.len() > MAX_MESSAGES || serde_json::to_vec(m)?.len() > MAX_HISTORY_BYTES {
        return Err(invalid(TRANSFER_TOO_LARGE));
    }
    for msg in &m.messages {
        if !matches!(msg.role.as_str(), "user" | "assistant")
            || msg.text.trim().is_empty()
            || OffsetDateTime::parse(&msg.created_at, &Rfc3339).is_err()
        {
            return Err(invalid(
                "Every transferred message needs a role, visible text and timestamp.",
            ));
        }
        if msg.text.encode_utf16().count() > 200_000 {
            return Err(invalid(
                "A message exceeds the transfer limit of 200,000 characters.",
            ));
        }
    }
    Ok(probe)
}

fn transcript(thread: &Thread) -> io::Result<Vec<SessionMessage>> {
    let mut messages = vec![];
    let mut bytes = 0;
    let mut fresh_context = false;
    for run in &thread.runs {
        if run.status.is_active() {
            return Err(invalid(
                "Wait for the current turn to finish before transferring.",
            ));
        }
        fresh_context |= run.fresh_context && run.scheduled_task.is_none();
        for ChatMessage {
            role,
            text,
            created_at,
            ..
        } in run.chat_messages()
        {
            if text.trim().is_empty() {
                continue;
            }
            bytes += text.len();
            if bytes > MAX_HISTORY_BYTES || messages.len() >= MAX_MESSAGES {
                return Err(invalid(TRANSFER_TOO_LARGE));
            }
            messages.push(SessionMessage {
                role: role.to_owned(),
                text: if role == "user" {
                    ice::prompt_context::readable(text).into_owned()
                } else {
                    text.to_owned()
                },
                created_at: created_at.to_owned(),
                fresh_context: role == "user" && std::mem::take(&mut fresh_context),
            });
        }
    }
    Ok(messages)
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
        if !thread.queued.is_empty()
            || thread.runs.last().map(|r| r.id) != Some(expected_last_run_id)
        {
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
        if !thread.can_edit_history() {
            return Err(invalid(
                "Wait for the current turn to finish before transferring.",
            ));
        }
        let environment_id = self.environment().id;
        tokio::task::spawn_blocking(move || {
            let migration = SessionMigration {
                environment_id,
                thread_id: thread.id.clone(),
                title: thread.title.clone(),
                last_run_id: expected_last_run_id,
                model: thread.model.clone(),
                driver,
                metadata: MigrationMetadata {
                    pinned_at: thread.metadata.pinned_at.clone(),
                    pin_order_key: thread.metadata.pin_order_key.clone(),
                    active_order_key: thread.metadata.active_order_key.clone(),
                    settled_at: thread.metadata.settled_at.clone(),
                    activated_at: thread.metadata.activated_at.clone(),
                },
                messages: transcript(&thread)?,
            };
            validate(&migration)?;
            Ok(migration)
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
