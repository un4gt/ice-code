use std::{io, sync::Arc};

use ice::orchestration::{ContextTransfer, InteractionMode, SideChat, Thread, Workspace};
use uuid::Uuid;

use super::{Orchestration, Prompt, transfer};

#[cfg(all(test, target_os = "windows"))]
mod tests;

const ID_PREFIX: &str = "side-chat-";

const SIDE_CHAT_FRAMING: &str = "You are in a side chat beside the main thread. \
The main thread may still be running in the same worktree. \
Answer the user's questions; do not continue or redo the main thread's task.";

#[derive(Clone, Debug)]
pub struct SideChatDraft {
    environment: Uuid,
    parent_created_at: String,
    thread_id: String,
    context: SideChat,
}

impl SideChatDraft {
    pub fn source_run_id(&self) -> Option<Uuid> {
        self.context.source_run_id
    }
}

/// Builds the T3-Code-aligned first-turn framing and live parent context for a side chat.
pub(super) fn inject_first_turn_context(workspace: &mut Workspace, thread_id: &str) {
    let Some(parent_id) = workspace
        .threads
        .get(thread_id)
        .and_then(|thread| thread.side_chat.as_ref())
        .map(|side| side.parent_id.clone())
    else {
        return;
    };
    if workspace.context_transfers.iter().any(|transfer| {
        transfer.target_thread == thread_id && transfer.status == "resolved_portable"
    }) {
        return;
    }
    let Some(parent) = workspace.threads.get(&parent_id).cloned() else {
        return;
    };
    let captured = SideChat::capture(&parent);
    let mut context = String::from(SIDE_CHAT_FRAMING);
    context.push_str("\n\nParent thread: \"");
    context.push_str(parent.title.trim());
    context.push_str("\" (threadId: ");
    context.push_str(&parent.id);
    context.push_str(")\n");
    if !captured.history.trim().is_empty() {
        context.push_str("Main thread activity up to this side chat's starting point:\n");
        context.push_str(captured.history.trim());
        context.push('\n');
    } else {
        context.push_str("The main thread has not completed any turns yet.\n");
    }
    context.push_str("\nUse ice_thread_read({\"threadId\":\"");
    context.push_str(&parent.id);
    context.push_str("\"}) to inspect the main thread's live state if needed.");

    if let Ok(child) = workspace.thread_mut(thread_id) {
        child.side_chat = Some(captured);
    }
    workspace.context_transfers.push(ContextTransfer {
        id: Uuid::new_v4(),
        source_thread: parent_id,
        target_thread: thread_id.to_owned(),
        status: "resolved_portable".into(),
        context: Some(context),
    });
}

impl Orchestration {
    pub(crate) async fn side_chat_availability(&self) -> io::Result<()> {
        Ok(())
    }

    pub(crate) fn fork_side_chat(&self, parent_id: &str, target: &str) -> io::Result<u64> {
        self.edit(|workspace| {
            if let Some(existing) = workspace.threads.get(target) {
                if existing.is_side_chat_of(parent_id) {
                    return Ok(());
                }
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Thread ID in use",
                ));
            }
            let parent = parent_thread(workspace, parent_id)?.clone();
            let context = SideChat::capture(&parent);
            let mut options = transfer::thread_options(&parent);
            options.interaction_mode = InteractionMode::Default;
            workspace.open_thread(
                target.into(),
                parent.project_id.clone(),
                "Side chat".into(),
                parent.model.clone(),
            )?;
            let child = workspace.thread_mut(target)?;
            child.branch = parent.branch;
            child.metadata.worktree_path = parent.metadata.worktree_path;
            child.metadata.parent_thread = Some(parent.id);
            child.metadata.model_options = Some(options);
            child.side_chat = Some(context);
            Ok(())
        })
        .map(|(_, seq)| seq)
    }

    pub(crate) fn prepare_side_chat(&self, parent_id: &str) -> io::Result<SideChatDraft> {
        self.read(|workspace| {
            let parent = parent_thread(workspace, parent_id)?;
            Ok(SideChatDraft {
                environment: self.environment().id,
                parent_created_at: parent.created_at.clone(),
                thread_id: format!("{ID_PREFIX}{}", Uuid::new_v4()),
                context: SideChat::capture(parent),
            })
        })?
    }

    pub(crate) fn send_side_chat(
        self: &Arc<Self>,
        parent_id: &str,
        thread_id: Option<&str>,
        prepared: Option<&SideChatDraft>,
        prompt: Prompt,
    ) -> io::Result<String> {
        let mut store = self.lock()?;
        let mut draft = store.workspace.clone();
        let parent = parent_thread(&draft, parent_id)?.clone();
        let id = match (thread_id, prepared) {
            (Some(id), None) => {
                child_thread(&draft, parent_id, id)?;
                id
            }
            (None, Some(prepared))
                if prepared.context.parent_id == parent_id
                    && prepared.parent_created_at == parent.created_at
                    && prepared.environment == self.environment().id =>
            {
                let id = &prepared.thread_id;
                if let Some(child) = draft.side_chat(parent_id) {
                    if &child.id != id {
                        return Err(io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            "Reopen this thread's existing side chat",
                        ));
                    }
                } else {
                    if draft.threads.contains_key(id) {
                        return Err(io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            "Thread ID is in use",
                        ));
                    }
                    let mut options = transfer::thread_options(&parent);
                    options.interaction_mode = InteractionMode::Default;
                    draft.open_thread(
                        id.clone(),
                        parent.project_id.clone(),
                        "Side chat".into(),
                        parent.model.clone(),
                    )?;
                    let child = draft.thread_mut(id)?;
                    child.branch = parent.branch;
                    child.metadata.worktree_path = parent.metadata.worktree_path;
                    child.metadata.parent_thread = Some(parent.id);
                    child.metadata.model_options = Some(options);
                    child.side_chat = Some(prepared.context.clone());
                }
                id
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "The side chat draft does not belong to this thread",
                ));
            }
        };
        let is_first_turn = draft
            .threads
            .get(id)
            .is_some_and(|thread| thread.runs.is_empty());
        self.apply_prompt(&mut store, draft, id, Some(prompt), false)?;
        if is_first_turn {
            self.start_initial_title(id, None);
        }
        Ok(id.to_owned())
    }

    pub(crate) fn delete_unused_side_chat(&self, thread_id: &str) -> io::Result<bool> {
        let (deleted, _) = self.edit(|workspace| {
            let Some(thread) = workspace.threads.get(thread_id) else {
                return Ok(false);
            };
            if !thread.is_side_chat() || thread.has_side_chat_usage() {
                return Ok(false);
            }
            workspace.threads.remove(thread_id);
            workspace
                .context_transfers
                .retain(|transfer| transfer.target_thread != thread_id);
            Ok(true)
        })?;
        Ok(deleted)
    }

    pub(crate) fn stop_side_chat(
        &self,
        parent_id: &str,
        thread_id: &str,
        run: Uuid,
    ) -> io::Result<()> {
        let mut store = self.lock()?;
        child_thread(&store.workspace, parent_id, thread_id)?;
        self.stop_turn(&mut store, thread_id, run)?;
        Ok(())
    }

    pub(crate) fn stop_thread_for_deletion(&self, thread_id: &str) -> io::Result<bool> {
        let store = self.lock()?;
        store
            .workspace
            .threads
            .get(thread_id)
            .ok_or_else(missing_thread)?;
        let mut active = false;
        for thread in store
            .workspace
            .threads
            .values()
            .filter(|thread| thread.id == thread_id || thread.is_side_chat_of(thread_id))
        {
            if let Some(run) = thread.runs.last().filter(|run| run.status.is_active()) {
                Self::interrupt_run(&store, &thread.id, run.id)?;
                active = true;
            }
        }
        Ok(active)
    }
}

pub(super) fn main_thread_only(workspace: &Workspace, id: &str) -> io::Result<()> {
    if workspace
        .threads
        .get(id)
        .map_or_else(|| id.starts_with(ID_PREFIX), |t| t.is_side_chat())
    {
        return Err(missing_thread());
    }
    Ok(())
}

fn parent_thread<'a>(workspace: &'a Workspace, parent_id: &str) -> io::Result<&'a Thread> {
    let parent = workspace
        .threads
        .get(parent_id)
        .ok_or_else(missing_thread)?;
    if parent.is_side_chat() || parent.is_subagent() || parent.metadata.archived_at.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Side chat requires an active main thread",
        ));
    }
    if !workspace.projects.contains_key(&parent.project_id) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Project does not exist",
        ));
    }
    Ok(parent)
}

fn child_thread<'a>(
    workspace: &'a Workspace,
    parent_id: &str,
    thread_id: &str,
) -> io::Result<&'a Thread> {
    workspace
        .threads
        .get(thread_id)
        .filter(|thread| thread.is_side_chat_of(parent_id))
        .map(std::sync::Arc::as_ref)
        .ok_or_else(missing_thread)
}

fn missing_thread() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "Thread does not exist")
}
