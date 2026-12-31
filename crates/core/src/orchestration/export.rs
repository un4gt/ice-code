//! Read-only transcript export from a complete server-side thread.

use std::io;

use super::{RunStatus, SubagentStatus, Thread, TimelineEntry};
use crate::prompt_context::{self, Reference};
use crate::provider::ProviderCatalog;

impl Thread {
    /// The server additionally checks the confirmed head against the live native history.
    pub fn can_export_codex_copy(&self, catalog: &ProviderCatalog) -> bool {
        catalog.driver.session_exports().codex_copy
            && self.metadata.native_handoff_id.is_none()
            && self.has_idle_native_history(catalog)
    }

    pub fn can_handoff_native(&self, catalog: &ProviderCatalog) -> bool {
        self.metadata.native_handoff_id.is_none() && self.can_sync_native(catalog)
    }

    /// Both directions require a stable history. A handoff already in progress
    /// can only be reclaimed with its matching token.
    pub fn can_sync_native(&self, catalog: &ProviderCatalog) -> bool {
        catalog.driver.supports_native_handoff()
            && self.has_idle_native_history(catalog)
            && self
                .runs
                .last()
                .is_some_and(|run| run.approvals.is_empty() && run.questions.is_empty())
    }

    fn has_idle_native_history(&self, catalog: &ProviderCatalog) -> bool {
        if self.model.instance_id != "codex"
            || !catalog.enabled_for(Some(&self.project_id))
            || !self.idle_for_history()
            || !self.queued.is_empty()
            || self.subagents.iter().any(|agent| {
                matches!(
                    agent.status,
                    SubagentStatus::Running | SubagentStatus::Pending
                )
            })
        {
            return false;
        }
        let Some(native) = self.native_id.as_deref().filter(|id| !id.is_empty()) else {
            return false;
        };
        self.runs.last().is_some_and(|run| {
            run.model.instance_id == self.model.instance_id
                && (self.local_runs().is_empty()
                    || run.provider_thread_id.as_deref() == Some(native))
                && run
                    .provider_turn_id
                    .as_ref()
                    .is_some_and(|id| !id.is_empty())
        })
    }
}

/// Include the inherited prefix of a fork. Only the current thread's saved
/// timeline is authoritative here, never the provider's potentially newer log.
pub fn markdown(thread: &Thread) -> io::Result<String> {
    let mut document = format!(
        "# {}\n\n- Project ID · {}\n- Thread ID · {}\n",
        label(&thread.title),
        label(&thread.project_id),
        label(&thread.id),
    );
    if let Some(branch) = &thread.branch {
        document.push_str(&format!("- Branch · {}\n", label(branch)));
    }
    document.push_str(
        "\n> This ICE Code transcript excludes unsynced external history, active turns, queued messages, tool output and attachment contents.\n",
    );

    let mut last_message = None;
    for (index, run) in thread.runs.iter().enumerate() {
        let status = match run.status {
            RunStatus::Starting | RunStatus::Running => continue,
            RunStatus::Completed => "",
            RunStatus::Interrupted => " · Interrupted",
            RunStatus::Failed => " · Failed",
        };
        let origin = if index < thread.metadata.inherited_runs {
            " · Inherited"
        } else {
            ""
        };
        // This also filters internal task deliveries while preserving any
        // genuine follow-up sent by the user during such a turn.
        for item in run.chat_timeline() {
            let (at, text, user_attachments) = match item {
                TimelineEntry::Prompt => (&run.requested_at, &run.prompt, Some(&run.attachments)),
                TimelineEntry::Steer(message) => (
                    &message.created_at,
                    &message.text,
                    Some(&message.attachments),
                ),
                TimelineEntry::Reply(reply) => (&reply.created_at, &reply.text, None),
                TimelineEntry::Activity(_) | TimelineEntry::Subagent(_) => continue,
            };
            if text.is_empty() && user_attachments.is_none_or(Vec::is_empty) {
                continue;
            }
            let role = if user_attachments.is_some() {
                "User"
            } else {
                "Assistant"
            };
            document.push_str(&format!(
                "\n## {role} · {}\n\n{} · {}{origin}{status}\n\n",
                label(at),
                label(&run.model.instance_id),
                label(&run.model.model),
            ));
            if let Some(attachments) = user_attachments {
                append_prompt(&mut document, text, &thread.id);
                for attachment in attachments {
                    let name = attachment
                        .name
                        .rsplit(['/', '\\'])
                        .next()
                        .unwrap_or_default();
                    document.push_str(&format!("\n\n> Attachment omitted · {}", label(name)));
                }
            } else {
                document.push_str(text);
            }
            document.push('\n');
            last_message = Some(at);
        }
    }
    let cutoff = last_message.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "This conversation has no saved messages from finished turns to export.",
        )
    })?;
    document.push_str(&format!(
        "\n---\n\nLast included message · {}\n",
        label(cutoff)
    ));
    Ok(document)
}

fn append_prompt(document: &mut String, prompt: &str, thread_id: &str) {
    // Inline Ice links can contain entire encoded terminal buffers, diffs
    // or surrounding context from another conversation.
    let (body, references) = prompt_context::extract(prompt);
    document.push_str(&body);
    for reference in references {
        if let Reference::Reply(quote) = &reference
            && quote.thread == thread_id
        {
            document.push_str("\n\n> ");
            document.push_str(&quote.text.replace('\n', "\n> "));
        } else {
            document.push_str("\n\n> Reference omitted · ");
            document.push_str(&label(reference.label()));
        }
        if let Some(comment) = reference.comment().filter(|text| !text.is_empty()) {
            document.push_str("\n\n");
            document.push_str(comment);
        }
    }
}

// Keep names and metadata on one line, outside the message's own Markdown.
fn label(value: &str) -> String {
    let mut escaped = String::new();
    for ch in value.chars() {
        if ch.is_control() {
            escaped.push(' ');
            continue;
        }
        if matches!(
            ch,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '|' | '#'
        ) {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestration::{
        Attachment, AttachmentKind, ModelSelection, Run, SteeredMessage, Workspace,
    };
    use uuid::Uuid;

    #[test]
    fn exports_visible_history_and_steering_without_internal_or_live_content() -> io::Result<()> {
        let mut workspace = Workspace::default();
        workspace.add_project("p".into(), Default::default(), "Project".into(), None)?;
        workspace.open_thread(
            "t".into(),
            "p".into(),
            "Title".into(),
            ModelSelection {
                instance_id: "codex".into(),
                model: "test".into(),
            },
        )?;
        let thread = workspace.thread_mut("t")?;
        thread.begin("first".into(), "原文\n\n第二段".into(), None)?;
        assert_eq!(
            markdown(thread).err().map(|e| e.kind()),
            Some(io::ErrorKind::InvalidInput)
        );
        let code = "```rust\n    fn example() {}\n```";
        thread.runs[0].update_reply("reply".into(), code, true);
        thread.runs[0].finish(RunStatus::Completed, None);
        thread.metadata.inherited_runs = 1;

        let internal = format!(
            "{}{}",
            Run::DELEGATED_TASK_COMPLETION_PREFIX,
            Uuid::new_v4()
        );
        thread.begin(internal, "private system prompt".into(), None)?;
        let run = &mut thread.runs[1];
        run.update_reply("hidden".into(), "private system reply", true);
        run.record_steering(SteeredMessage {
            receipt: None,
            id: "follow-up".into(),
            text: prompt_context::compose(
                "继续",
                &[Reference::terminal(
                    "id",
                    "pwsh",
                    1,
                    1,
                    "private log".into(),
                )],
            ),
            attachments: vec![Attachment {
                id: Uuid::new_v4(),
                name: "private/image.png".into(),
                kind: AttachmentKind::Image,
                bytes: 1,
                mime_type: None,
            }],
            created_at: "2026-12-25T00:00:00Z".into(),
        });
        run.update_reply("visible".into(), "收到", true);
        run.finish(RunStatus::Completed, None);
        thread.begin("live".into(), "private pending prompt".into(), None)?;
        thread.runs[2].update_reply("partial".into(), "private unfinished reply", true);

        let document = markdown(thread)?;
        assert!(document.contains("Inherited"));
        assert!(document.contains("原文\n\n第二段"));
        assert!(document.contains(code));
        assert!(document.contains("继续"));
        assert!(document.contains("收到"));
        assert!(document.contains("image.png"));
        assert!(!document.contains("snapshot="));
        assert!(!document.contains("private"));
        assert_eq!(document.matches("## User").count(), 2);
        assert_eq!(document.matches("## Assistant").count(), 2);
        Ok(())
    }
}
