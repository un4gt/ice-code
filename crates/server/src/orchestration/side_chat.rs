use std::{io, sync::Arc};

use ice::orchestration::{SideChat, Thread, Workspace};
use uuid::Uuid;

use super::{CODEX_INSTANCE, Orchestration, Prompt};

#[cfg(all(test, target_os = "windows"))]
mod tests;

const ID_PREFIX: &str = "side-chat-";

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

pub(super) fn reader() -> Option<crate::provider::codex::SideChatReader> {
    #[cfg(target_os = "windows")]
    {
        Some(crate::local::files::read_for_side_chat)
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

impl Orchestration {
    pub(crate) async fn side_chat_availability(&self) -> io::Result<()> {
        super::Codex::check_side_chat(&self.codex_executable(), self.userdata(), reader()).await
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
            let parent = parent_thread(workspace, parent_id)?;
            let context = SideChat::capture(parent);
            let branch = parent.branch.clone();
            workspace.open_thread(
                target.into(),
                parent.project_id.clone(),
                "Side chat".into(),
                parent.model.clone(),
            )?;
            let child = workspace.thread_mut(target)?;
            child.branch = branch;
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
        if prompt.model.is_some() || prompt.options != Default::default() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Side chat uses its fixed read-only settings",
            ));
        }
        let mut store = self.lock()?;
        let mut draft = store.workspace.clone();
        let parent = parent_thread(&draft, parent_id)?;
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
                    let project = parent.project_id.clone();
                    let model = parent.model.clone();
                    let branch = parent.branch.clone();
                    if draft.threads.contains_key(id) {
                        return Err(io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            "Thread ID is in use",
                        ));
                    }
                    draft.open_thread(id.clone(), project, "Side chat".into(), model)?;
                    let child = draft.thread_mut(id)?;
                    child.branch = branch;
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
        self.apply_prompt(&mut store, draft, id, Some(prompt), false)?;
        Ok(id.to_owned())
    }

    pub(crate) fn stop_side_chat(
        &self,
        parent_id: &str,
        thread_id: &str,
        run: Uuid,
    ) -> io::Result<()> {
        let store = self.lock()?;
        child_thread(&store.workspace, parent_id, thread_id)?;
        Self::interrupt_run(&store, thread_id, run)?;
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
    if parent.is_side_chat() || parent.metadata.archived_at.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Side chat requires an active main thread",
        ));
    }
    if parent.model.instance_id != CODEX_INSTANCE
        || !workspace.projects.contains_key(&parent.project_id)
    {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Side chat requires a local Codex workspace",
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
