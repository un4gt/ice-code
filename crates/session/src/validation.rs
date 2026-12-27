use ice::{
    client::{MigrationMetadata, MigrationProbe, SessionMessage, SessionMigration},
    orchestration::{ChatMessage, Thread},
    provider::ProviderDriver,
};
use std::io;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

pub const MAX_HISTORY_BYTES: usize = 4 * 1024 * 1024;
const MAX_MESSAGES: usize = 2_000;
const TRANSFER_TOO_LARGE: &str = "The conversation exceeds 2,000 messages or 4 MiB. Fork at an earlier reply and transfer that branch.";

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

pub fn validate_probe(m: &MigrationProbe) -> io::Result<()> {
    if !m.driver.supports_session_migration() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "This provider cannot import a native session.",
        ));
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

pub fn validate(m: &SessionMigration) -> io::Result<MigrationProbe> {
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

/// Materialize only portable text and sidebar metadata for the confirmed turn.
pub fn prepare(
    thread: &Thread,
    environment_id: Uuid,
    expected_last_run_id: Uuid,
    driver: ProviderDriver,
) -> io::Result<SessionMigration> {
    if !crate::matches_head(thread, expected_last_run_id) {
        return Err(invalid(
            "The conversation changed or has queued messages. Review it before transferring.",
        ));
    }
    if !thread.can_edit_history() {
        return Err(invalid(
            "Wait for the current turn to finish before transferring.",
        ));
    }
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
        messages: transcript(thread)?,
    };
    validate(&migration)?;
    Ok(migration)
}
