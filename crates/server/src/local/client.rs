//! Local implementations of the service boundaries used by the desktop views.
use super::*;
use crate::orchestration::QueueChange;
use ice::client::{ChatService, ProjectService, QueueUpdate};

#[async_trait::async_trait]
impl ChatService for Session {
    fn to_owned_service(&self) -> Box<dyn ChatService> {
        Box::new(self.clone())
    }

    async fn composer_inventory(
        &self,
        instance: &str,
        cwd: &Path,
    ) -> io::Result<ice::provider::inventory::Inventory> {
        Session::composer_inventory(self, instance, cwd).await
    }

    async fn dispatch_message(
        &self,
        thread_id: String,
        model: ModelSelection,
        message: OutgoingMessage,
        files: Vec<PathBuf>,
        mode: ice::provider::DispatchMode,
        fresh_context: bool,
    ) -> io::Result<String> {
        Session::dispatch_message(self, thread_id, model, message, files, mode, fresh_context).await
    }

    fn send_message(
        &self,
        target: MessageTarget,
        model: ModelSelection,
        message: OutgoingMessage,
        title_model: Option<String>,
        files: Vec<PathBuf>,
    ) -> io::Result<String> {
        Session::send_message(self, target, model, message, title_model, files)
    }

    async fn send_queued_now(
        &self,
        thread_id: &str,
        queued: Uuid,
        target: Option<Uuid>,
    ) -> io::Result<()> {
        if let Some(target) = target {
            self.0
                .promote_to_steer(thread_id, queued, target, |_| Ok(()))
                .await?;
        } else {
            self.0.start_queued(thread_id, queued)?;
        }
        Ok(())
    }

    async fn resume_queue(&self, thread_id: &str, expected_first: Uuid) -> io::Result<()> {
        self.0.resume_queue(thread_id, expected_first)?;
        Ok(())
    }

    fn update_queued(&self, thread_id: &str, queued: Uuid, update: QueueUpdate) -> io::Result<()> {
        let QueueUpdate::Edit {
            text,
            retained,
            files,
        } = update
        else {
            self.0
                .change_queued(thread_id, queued, QueueChange::Cancel, |_| Ok(()))?;
            return Ok(());
        };
        if retained.len() + files.len() > MAX_ATTACHMENTS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Too many attachments",
            ));
        }
        let staged = attachments::StagedAttachments::stage(&self.0.attachment_root(), files)?;
        let change = QueueChange::Edit {
            text,
            attachments: Some(retained.iter().chain(&staged.files).cloned().collect()),
        };
        self.0
            .change_queued(thread_id, queued, change, |workspace| {
                let original = workspace
                    .threads
                    .get(thread_id)
                    .and_then(|thread| thread.queued.iter().find(|item| item.run.id == queued))
                    .ok_or_else(|| {
                        io::Error::new(io::ErrorKind::NotFound, "The queued message was not found.")
                    })?;
                if retained
                    .iter()
                    .any(|file| !original.run.attachments.contains(file))
                {
                    return Err(io::Error::other("The queued attachments have changed."));
                }
                Ok(())
            })?;
        staged.keep();
        Ok(())
    }

    fn interrupt(&self, thread_id: &str, run: Uuid) -> io::Result<()> {
        Session::interrupt(self, thread_id, run)
    }

    fn respond_to_approval(
        &self,
        thread_id: &str,
        run: Uuid,
        approval: Uuid,
        approved: bool,
    ) -> io::Result<()> {
        Session::respond_to_approval(self, thread_id, run, approval, approved)
    }

    fn answer_secret(&self, thread: &str, request: Uuid, answer: SecretAnswer) -> io::Result<()> {
        Session::answer_secret(self, thread, request, answer)
    }

    async fn resolve_link_request(
        &self,
        thread: &str,
        request_id: &str,
        decision: LinkDecision,
    ) -> io::Result<()> {
        Session::resolve_link_request(self, thread, request_id, decision).await
    }

    async fn resolve_thread_handoff(
        &self,
        thread: &str,
        decision: HandoffDecision,
    ) -> io::Result<()> {
        Session::resolve_thread_handoff(self, thread, decision).await
    }

    fn dismiss_question(&self, thread: &str, request: Uuid) -> io::Result<()> {
        Session::dismiss_question(self, thread, request)
    }

    async fn answer_questions(
        &self,
        thread: &str,
        request: Uuid,
        answers: serde_json::Map<String, serde_json::Value>,
    ) -> io::Result<()> {
        Session::answer_questions(self, thread, request, answers).await
    }

    async fn upload_feedback(&self, thread: &str, reason: Option<&str>) -> io::Result<String> {
        Session::upload_feedback(self, thread, reason).await
    }
}

#[async_trait::async_trait]
impl ProjectService for Session {
    fn to_owned_service(&self) -> Box<dyn ProjectService> {
        Box::new(self.clone())
    }

    async fn generate_commit_subject(
        &self,
        thread_id: &str,
        stage_all: bool,
    ) -> io::Result<String> {
        Session::generate_commit_subject(self, thread_id, stage_all).await
    }

    fn create_git_project(
        &self,
        parent: &Path,
        cwd: &Path,
        name: &str,
        remote: Option<&str>,
    ) -> io::Result<Project> {
        Session::create_git_project(self, parent, cwd, name, remote)
    }

    async fn previous_subagents(&self, thread_id: &str) -> io::Result<Vec<Subagent>> {
        Session::previous_subagents(self, thread_id).await
    }

    fn data_directory(&self) -> &Path {
        Session::data_directory(self)
    }

    fn environment(&self) -> &EnvironmentIdentity {
        Session::environment(self)
    }

    fn project_root(&self, project_id: &str) -> io::Result<PathBuf> {
        Session::project_root(self, project_id)
    }
}
