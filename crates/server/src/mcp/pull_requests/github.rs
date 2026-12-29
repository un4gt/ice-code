use std::io;

use ice_server_mcp::github::{self, Host};
use serde_json::{Value, json};

use super::{Context, Result, child_report, forge, insert, same, update_link};
pub(super) use github::{observation, state};

#[cfg(test)]
mod tests;

pub(super) async fn call(context: &Context<'_>, name: &str, args: Value) -> Result<Value> {
    let scope = forge::project(context, None, None).await?;
    let repo = forge::configured_repo(&scope, args["repository"].as_str())?;
    let client = forge::client()?;
    let mut result = github::call(context, &client, &repo, &scope.root, name, args).await?;
    if name == "pull_request_create" {
        child_report(context, &context.caller.thread_id, &mut result)?;
    }
    Ok(result)
}

impl Host for Context<'_> {
    fn authorize_write(&self) -> io::Result<()> {
        self.service.read(|workspace| {
            self.write_thread(workspace, &self.caller.thread_id)
                .map(|_| ())
        })?
    }

    fn authorize_rerun(&self) -> io::Result<()> {
        self.service
            .read(|workspace| self.active_caller(workspace).map(|_| ()))?
    }

    fn allow_hooks(&self) -> bool {
        self.caller.options.permissions == Some(ice::orchestration::PermissionMode::FullAccess)
    }

    fn checks_pending(&self, id: &Value) {
        let thread = &self.caller.thread_id;
        // The rerun has already been accepted. A watch update must not prompt a retry.
        if let Err(error) = self.service.edit(|workspace| {
            let thread = workspace.thread_mut(thread)?;
            if let Some(link) = thread
                .metadata
                .pull_requests
                .iter_mut()
                .find(|link| same(link, id) && link["watching"] == true)
            {
                link["observed"]["checks"] = json!("pending");
            }
            Ok(())
        }) {
            tracing::warn!(kind = ?error.kind(), "could not update the pull request watch after a CI rerun");
        }
    }

    fn sync_link(&self, id: &Value, pull: &Value, source: Option<&str>) -> io::Result<()> {
        let thread = &self.caller.thread_id;
        if source.is_none()
            && !self.service.read(|workspace| {
                workspace.threads.get(thread).is_some_and(|thread| {
                    thread
                        .metadata
                        .pull_requests
                        .iter()
                        .any(|link| same(link, id))
                })
            })?
        {
            return Ok(());
        }
        self.service.edit(|workspace| {
            self.write_thread(workspace, thread)?;
            let record = workspace.thread_mut(thread)?;
            let links = &mut record.metadata.pull_requests;
            if let Some(source) = source {
                insert(links, id, source);
            }
            if let Some(link) = links.iter_mut().find(|link| same(link, id)) {
                update_link(link, pull);
                if state(pull) == "merged" {
                    link["watching"] = json!(false);
                    if !record.runs.last().is_some_and(|run| run.status.is_active()) {
                        record.metadata.settled_at = Some(super::timestamp());
                    }
                }
            }
            Ok(())
        })?;
        Ok(())
    }
}
