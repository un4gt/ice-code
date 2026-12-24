use super::composer::{Composer, DraftFile, Message};
use crate::app::{
    backend::Backend,
    settings::Settings,
    workbench::{Workbench, interaction_tests::Interface},
};
use ice::orchestration::ModelSelection;
use ice::{config::ConfigFile, orchestration::RunStatus};
use ice_code_server::local::Session;
use iced::widget::text_editor;

fn paste(composer: &mut Composer, value: &str) {
    let _ = composer.update(
        Message::Edit(text_editor::Action::Edit(text_editor::Edit::Paste(
            value.to_owned().into(),
        ))),
        None,
    );
}

#[test]
fn provider_notice_is_shown_once_and_retry_requires_an_unsent_message()
-> Result<(), Box<dyn std::error::Error>> {
    use ice::orchestration::Workspace;
    use ice::provider::failure::{FailureCode, FailureStage, ProviderFailure};
    use ice_desktop_i18n::Locale;

    let mut workspace = Workspace::default();
    workspace.add_project("p".into(), std::env::temp_dir(), "Project".into(), None)?;
    let model = ModelSelection {
        instance_id: "antigravity".into(),
        model: "test".into(),
    };
    workspace.open_thread("t".into(), "p".into(), "Thread".into(), model)?;
    let thread = workspace.thread_mut("t")?;
    let mut notices = super::notifications::Notifications::default();
    thread.begin("m".into(), "message".into(), None)?;
    notices.observe_provider(Some(thread), None, None);
    let failure = ProviderFailure::new(FailureCode::ModelOptionsUnavailable, FailureStage::Resume);
    let run = &mut thread.runs[0];
    let id = run.id;
    run.finish(RunStatus::Failed, Some(failure.to_string()));
    run.provider_failure = Some(failure);
    let (title, hint) = Locale::ZhCn.provider_failure(failure);
    assert_eq!(title, "恢复会话时未能获取模型选项");
    assert!(hint.contains("尚未发送"));
    notices.observe_provider(Some(thread), None, None);
    let toast = notices.last_toast().ok_or("missing provider error")?;
    let toast_id = toast.id;
    assert!(matches!(&toast.action,
        Some((_, super::Message::Transcript(super::transcript::Message::RetryUnsent { thread_id, run_id })))
            if thread_id == "t" && *run_id == id
    ));
    thread.metadata.queue_held = true;
    notices.observe_provider(Some(thread), None, None);
    assert!(
        notices
            .last_toast()
            .is_some_and(|toast| toast.id == toast_id && toast.action.is_none())
    );
    notices.dismiss(toast_id);
    thread.metadata.queue_held = false;
    notices.observe_provider(Some(thread), None, None);
    notices.observe_provider(None, None, None);
    notices.observe_provider(Some(thread), None, None);
    assert!(notices.last_toast().is_none());

    thread.begin("m2".into(), "second message".into(), None)?;
    let run = &mut thread.runs[1];
    let failure = ProviderFailure::new(FailureCode::AuthRequired, FailureStage::Prompt);
    run.finish(RunStatus::Failed, Some(failure.to_string()));
    run.provider_failure = Some(failure);
    notices.observe_provider(Some(thread), None, None);
    assert!(
        notices
            .last_toast()
            .is_some_and(|toast| toast.action.is_none())
    );
    assert!(
        !Locale::ZhCn
            .provider_failure(failure)
            .1
            .contains("尚未发送")
    );
    Ok(())
}

#[tokio::test]
async fn message_appears_before_dispatch_and_survives_either_confirmation_order()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let session =
        Session::open_with_config(dir.path(), ConfigFile::new(dir.path().join("config.toml")))?;
    let settings = Settings::load_for_test(dir.path());
    let mut state = Backend::default();
    state.session = Some(session);
    state.providers = Some(serde_json::from_value(serde_json::json!({
        "codex": {"instance_id":"codex", "display_name":"Codex", "driver":"codex", "enabled":true,
            "available":true, "installed":true, "checked_at":"",
            "models":[{"slug":"test","name":"Test","is_default":true,"reasoning_efforts":[],"supports_fast":false}]}
    }))?);
    state
        .workspace
        .add_project("p".into(), dir.path().into(), "Project".into(), None)?;
    let mut wb = Workbench::default();
    let _ = wb.sync(&state);
    let size = iced::Size::new(1100.0, 700.0);
    let mut ui = Interface::new(size).await?;
    let render = |ui: &mut Interface, wb: &Workbench, state: &Backend| {
        ui.prepare(wb.view(state, &settings, size, false), None).0
    };
    let prompt = "同一条消息";
    for new_thread in [true, false] {
        paste(&mut wb.composer, prompt);
        let target = wb.composer.active_target().ok_or("target")?;
        // Leave the send task unpolled, so no server operation can produce this frame.
        let _ = wb.update_composer(Message::Send, &state, &settings);
        let pending = wb.composer.pending().ok_or("missing local echo")?;
        let (id, thread) = (pending.id.clone(), pending.thread.clone());
        let first = render(&mut ui, &wb, &state);
        assert!(first.at(prompt).is_some());
        assert!(first.at("Starting…").is_some());
        assert!(wb.composer.draft_prompt().is_empty());
        paste(&mut wb.composer, prompt);
        let _ = wb.update_composer(Message::Send, &state, &settings);
        assert_eq!(wb.composer.pending().map(|p| &p.id), Some(&id));
        let sent = Message::Sent {
            target,
            prompt: prompt.into(),
            result: Ok(thread.clone()),
        };
        if new_thread {
            let _ = wb.update_composer(sent.clone(), &state, &settings);
            // An unrelated snapshot can arrive before the new thread is listed.
            let _ = wb.sync(&state);
            assert_eq!(wb.thread.as_deref(), Some(thread.as_str()));
            assert!(render(&mut ui, &wb, &state).at("Starting…").is_some());
            state.workspace.open_thread(
                thread.clone(),
                "p".into(),
                "Thread".into(),
                ModelSelection {
                    instance_id: "codex".into(),
                    model: "test".into(),
                },
            )?;
        } else {
            // The previous run has identical text but must not acknowledge this submission.
            let _ = wb.sync(&state);
            assert!(!wb.composer.pending_confirmed());
        }
        let record = state.workspace.thread_mut(&thread)?;
        record.begin(id, prompt.into(), None)?;
        record
            .runs
            .last_mut()
            .ok_or("missing run")?
            .finish(RunStatus::Completed, None);
        let _ = wb.sync(&state);
        assert!(render(&mut ui, &wb, &state).at("Starting…").is_none());
        if !new_thread {
            let _ = wb.update_composer(sent, &state, &settings);
        }
        assert!(wb.composer.pending().is_none());
        assert_eq!(wb.composer.draft_prompt(), prompt);
        let _ = wb
            .composer
            .update(Message::Edit(text_editor::Action::SelectAll), None);
    }

    paste(&mut wb.composer, "retry this");
    wb.composer
        .attach_for_test(DraftFile::Selected("notes.txt".into()))?;
    let target = wb.composer.active_target().ok_or("target")?;
    let _ = wb.update_composer(Message::Send, &state, &settings);
    assert!(render(&mut ui, &wb, &state).at("notes.txt").is_some());
    paste(&mut wb.composer, "new edit");
    let _ = wb.update_composer(
        Message::Sent {
            target,
            prompt: "retry this".into(),
            result: Err("send failed".into()),
        },
        &state,
        &settings,
    );
    assert!(wb.composer.pending().is_none());

    assert_eq!(wb.composer.draft_prompt(), "retry this\nnew edit");
    assert_eq!(wb.composer.draft_files().len(), 1);
    let toast = wb.notifications.last_toast().ok_or("missing send error")?;
    assert!(matches!(toast.kind, shadcn_iced::sonner::Kind::Error));
    assert_eq!(toast.description.as_deref(), Some("send failed"));
    let error_id = toast.id;

    state.providers = None;
    let _ = wb.update_composer(Message::Send, &state, &settings);
    let _ = render(&mut ui, &wb, &state);
    let _ = render(&mut ui, &wb, &state);
    let warning = wb
        .notifications
        .last_toast()
        .ok_or("missing provider warning")?;
    assert!(matches!(warning.kind, shadcn_iced::sonner::Kind::Warning));
    assert_eq!(warning.id, error_id + 1);
    assert!(wb.composer.pending().is_none());
    assert_eq!(wb.composer.draft_prompt(), "retry this\nnew edit");
    assert_eq!(wb.composer.draft_files().len(), 1);
    Ok(())
}
