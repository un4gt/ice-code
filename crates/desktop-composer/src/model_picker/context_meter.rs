use ice::{
    client::{MessageTarget, OutgoingMessage},
    orchestration::{ContextUsage, Thread},
    provider::{DispatchMode, ProviderDriver},
};
use ice_ui::Element;
use iced::Task;
use iced_context_window::{Command, ContextWindow, Event, Style};
use uuid::Uuid;

use super::{Context, ModelPicker};
use crate::{Action, Composer, Draft, Message, Service, i18n, style::Colors};

/// Build the same capability and disabled state for display and for click-time validation.
fn command(
    draft: &Draft,
    thread: &Thread,
    driver: ProviderDriver,
    usage: &ContextUsage,
    compacting: bool,
) -> Option<Command<'static>> {
    if !thread.supports_manual_compaction(driver, Some(usage)) {
        return None;
    }
    let labels = i18n::composer();
    let busy =
        crate::active_run(Some(thread)).is_some() || draft.sending || draft.pending.is_some();
    let disabled_reason = if compacting {
        None
    } else if busy {
        Some(labels.context_compact_busy)
    } else if !thread.queued.is_empty() {
        Some(labels.context_compact_queued)
    } else {
        None
    };
    Some(Command {
        label: if compacting {
            labels.context_compacting
        } else {
            labels.context_compact
        },
        disabled_reason,
    })
}

impl ModelPicker {
    pub(crate) fn context_meter(
        &self,
        draft: &Draft,
        context: Option<Context<'_>>,
        cs: Colors,
    ) -> Option<Element<'static, Message>> {
        let context = context?;
        let thread = context.thread?;
        let model = draft.selection.model(context)?;
        let run = thread.local_runs().last()?;
        if draft.fresh_context || !model.matches(&thread.model) || run.model != thread.model {
            return None;
        }
        let locale = i18n::current();
        let labels = locale.composer();
        let driver = model.catalog.driver;
        let compacting = draft.compact_request.is_some()
            || (run.status.is_active() && (run.is_compact_command() || run.is_compacting()));
        let usage = thread.context_usage();
        let mut window = ContextWindow {
            title: labels.context_window,
            summary: String::new(),
            fraction: None,
            processed: None,
            cost: None,
            note: None,
            command: None,
            compacting,
            pinned: self.context_open,
            style: Style {
                surface: cs.surface,
                popup: cs.surface_overlay,
                text: cs.text,
                muted: cs.muted,
                border: cs.border,
                danger: cs.danger,
                font: ice_ui::ui_font(),
                medium: ice_ui::ui_font_medium(),
            },
        };
        if let Some(usage) = usage {
            window.command = command(draft, thread, driver, &usage, compacting);
            let used = short(usage.used_tokens);
            if let Some(limit) = usage.max_tokens.filter(|&limit| limit > 0) {
                let fraction = usage.used_tokens.min(limit) as f64 / limit as f64;
                let pct = if fraction < 0.1 {
                    (fraction * 1000.0).round() / 10.0
                } else {
                    (fraction * 100.0).round()
                };
                window.fraction = Some(fraction as f32);
                window.summary = format!("{pct}%  ·  {used}/{}", short(limit));
            } else {
                window.summary = locale.context_used(&used);
            }
            window.processed = usage
                .total_processed_tokens
                .filter(|&n| n > 0)
                .map(|n| (labels.context_processed, short(n)));
            window.cost = usage.cost.as_ref().and_then(|cost| {
                let amount = cost.amount.as_f64()?;
                let currency = cost.currency.trim();
                let value = if currency.eq_ignore_ascii_case("USD") {
                    format!("${amount:.2}")
                } else {
                    format!("{amount:.2} {currency}")
                };
                Some((labels.context_cost, value))
            });
            window.note = if usage.max_tokens.is_none_or(|limit| limit == 0) {
                Some(labels.context_unknown_limit.to_owned())
            } else if let Some(threshold) = usage
                .auto_compact_threshold
                .filter(|&n| n > 0 && usage.max_tokens.is_some_and(|limit| n < limit))
            {
                Some(locale.context_auto_at(&short(threshold)))
            } else if driver == ProviderDriver::Codex && !thread.is_side_chat() {
                Some(labels.context_auto.to_owned())
            } else {
                None
            };
        } else {
            // The provider may finish compaction before sending its next usage sample.
            if (!compacting && !run.completed_compaction())
                || thread.native_id.is_none()
                || run.provider_thread_id != thread.native_id
            {
                return None;
            }
            window.summary = if compacting {
                labels.context_compacting
            } else {
                labels.context_compacted
            }
            .to_owned();
            window.note = Some(labels.context_waiting.to_owned());
        }
        let run_id = run.id;
        Some(window.view().map(move |event| match event {
            Event::Pin(open) => Message::ModelPicker(super::Message::ContextOpen(open)),
            Event::Compact => Message::CompactContext(run_id),
        }))
    }
}

fn short(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        1000..10_000 => format!("{}k", (n as f64 / 100.0).round() / 10.0),
        10_000..999_500 => format!("{}k", (n + 500) / 1000),
        _ => format!("{}m", (n as f64 / 100_000.0).round() / 10.0),
    }
}

impl Composer {
    /// Send a provider command without borrowing the draft text, files or its submission lifecycle.
    pub(crate) fn compact_context(
        &mut self,
        context: crate::Context<'_>,
        expected_run: Uuid,
    ) -> Action {
        let (Some(target), Some(thread), Some(picker)) =
            (self.active.clone(), context.thread, context.picker())
        else {
            return Action::None;
        };
        let draft = self.current();
        if target.thread.as_deref() != Some(&thread.id)
            || target.project != thread.project_id
            || draft.fresh_context
            || draft.compact_request.is_some()
            || thread
                .local_runs()
                .last()
                .is_none_or(|r| r.id != expected_run)
        {
            return Action::None;
        }
        let (Some(usage), Some(selected)) = (thread.context_usage(), draft.selection.model(picker))
        else {
            return Action::None;
        };
        if !selected.matches(&thread.model)
            || !command(draft, thread, selected.catalog.driver, &usage, false)
                .is_some_and(|command| command.disabled_reason.is_none())
        {
            return Action::None;
        }
        if let Some(reason) = draft.selection.permission_error(picker) {
            return Action::warning(reason);
        }
        let options = draft.selection.options_for(selected, picker);
        let message = OutgoingMessage::new("/compact".into(), options);
        let request = message.id;
        self.drafts
            .entry(target.clone())
            .or_default()
            .compact_request = Some(request);
        self.model_picker.context_open = true;
        let thread_id = thread.id.clone();
        let model = thread.model.clone();
        let dispatch = DispatchMode::StartImmediately;
        let task = match context.service {
            Service::Local(session) => {
                let session = session.to_owned_service();
                Task::future(async move {
                    session
                        .dispatch_message(thread_id, model, message, vec![], dispatch, false)
                        .await
                })
            }
            Service::Remote(remote) => {
                let remote = remote.clone();
                let selection =
                    ice::provider::catalog_model_config(picker.catalogs, &model, &message.options);
                let destination = MessageTarget {
                    project_id: target.project.clone(),
                    thread_id: Some(thread_id),
                    draft_id: None,
                    workspace_strategy: None,
                };
                Task::future(async move {
                    remote
                        .send(destination, selection, message, dispatch, false, &[])
                        .await
                })
            }
        };
        Action::Task(task.map(move |result| Message::CompactSubmitted {
            target: target.clone(),
            request,
            result: result.map(|_| ()).map_err(|err| err.to_string()),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Defaults, DraftFile};
    use ice::{
        config::ConfigFile,
        orchestration::{ModelSelection, Run, RunStatus, Workspace},
    };
    use ice_code_server::local::Session;
    use ice_ui::{style::Appearance, test_interface::Interface};
    use iced::{Size, mouse, widget::text_editor};

    #[tokio::test]
    async fn compact_click_is_scoped_to_the_current_turn_and_preserves_the_draft()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let session =
            Session::open_with_config(dir.path(), ConfigFile::new(dir.path().join("config.toml")))?;
        let catalogs = serde_json::from_value(serde_json::json!({"codex":{
            "instance_id":"codex","display_name":"Codex","driver":"codex","enabled":true,
            "available":true,"installed":true,"checked_at":"",
            "models":[{"slug":"m","name":"Model","is_default":true,"reasoning_efforts":[],"supports_fast":false}]
        }}))?;
        let mut workspace = Workspace::default();
        let model = ModelSelection {
            instance_id: "codex".into(),
            model: "m".into(),
        };
        workspace.add_project("p".into(), dir.path().into(), "Project".into(), None)?;
        workspace.open_thread("t".into(), "p".into(), "Thread".into(), model.clone())?;
        let thread = workspace.thread_mut("t")?;
        thread.native_id = Some("session".into());
        let mut run = Run::new(
            model,
            Default::default(),
            "original".into(),
            "hello".into(),
            vec![],
        );
        run.provider_thread_id = thread.native_id.clone();
        run.context_usage = Some(ContextUsage {
            used_tokens: 173_508,
            max_tokens: Some(258_400),
            total_processed_tokens: Some(1_245_860),
            ..Default::default()
        });
        run.finish(RunStatus::Completed, None);
        thread.runs.push(run);
        let context = || crate::Context {
            service: Service::Local(&session),
            catalog: Some(&catalogs),
            thread: Some(&workspace.threads["t"]),
            favorites: &[],
            side_chat: false,
            follow_up_behavior: crate::FollowUpBehavior::Steer,
            slash_skills: false,
            title_model: None,
            directory: Some(dir.path()),
            defaults: Defaults::new(&workspace, Some("p")),
        };
        let mut composer = Composer::default();
        composer.select(Some("p"), Some("t"));
        let draft = composer.edit().ok_or("draft")?;
        draft
            .text
            .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
                "keep me".to_owned().into(),
            )));
        draft
            .files
            .push(DraftFile::Selected(dir.path().join("note.txt")));
        composer.model_picker.context_open = true;
        let mut ui = Interface::new(Size::new(420., 320.)).await?;
        let mut frame = |input| {
            let meter = composer
                .model_picker
                .context_meter(
                    composer.current(),
                    context().picker(),
                    Appearance::Light.colors(),
                )
                .ok_or("meter")?;
            Ok::<_, &'static str>(ui.prepare(meter, input))
        };
        let (labels, _) = frame(None)?;
        assert!(labels.at("67%  ·  174k/258k").is_some());
        assert!(labels.at("1.2m").is_some());
        let point = labels
            .at(i18n::composer().context_compact)
            .ok_or("compact button")?;
        let mut events = Vec::new();
        for event in [
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            events.extend(frame(Some((iced::Event::Mouse(event), point)))?.1);
        }
        let action = events
            .into_iter()
            .find(|e| matches!(e, Message::CompactContext(_)))
            .ok_or("click")?;
        // Leave the task unpolled. The button must lock before either server response arrives.
        assert!(matches!(
            composer.update(action.clone(), Some(context())),
            Action::Task(_)
        ));
        assert!(matches!(
            composer.update(action.clone(), Some(context())),
            Action::None
        ));
        let request = composer.current().compact_request.ok_or("request")?;
        let target = composer.active.clone().ok_or("target")?;
        assert!(composer.pending().is_none());
        composer.select(Some("p"), Some("another"));
        assert!(matches!(
            composer.update(action.clone(), Some(context())),
            Action::None
        ));
        composer.update(
            Message::CompactSubmitted {
                target: target.clone(),
                request,
                result: Err("offline".into()),
            },
            None,
        );
        composer.select(Some("p"), Some("t"));
        assert!(composer.current().compact_request.is_none());

        // An acknowledgement can precede the new run in a remote snapshot.
        assert!(matches!(
            composer.update(action, Some(context())),
            Action::Task(_)
        ));
        let retry = composer.current().compact_request.ok_or("retry")?;
        assert_ne!(retry, request);
        composer.update(
            Message::CompactSubmitted {
                target,
                request: retry,
                result: Ok(()),
            },
            None,
        );
        composer.sync(Some(&workspace.threads["t"]), &workspace);
        assert_eq!(composer.current().compact_request, Some(retry));
        let thread = workspace.thread_mut("t")?;
        thread.runs.push(Run::new(
            thread.model.clone(),
            Default::default(),
            retry.to_string(),
            "/compact".into(),
            vec![],
        ));
        composer.sync(Some(&workspace.threads["t"]), &workspace);
        assert!(composer.current().compact_request.is_none());
        assert_eq!(composer.current().text.prompt(), "keep me");
        assert_eq!(composer.current().files.len(), 1);
        Ok(())
    }
}
