use super::*;
use ice::client::MigrationPreview;
use ice::{orchestration::ModelSelection, provider::ProviderDriver};
use iced::futures::StreamExt;
use std::fs;

async fn drive(task: Task<Message>) -> io::Result<Event> {
    if let Some(mut stream) = iced_runtime::task::into_stream(task) {
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(Message::Sessions(SessionEvent::Migration(event))) =
                action
            {
                return Ok(event);
            }
        }
    }
    Err(io::Error::other("missing migration event"))
}

#[tokio::test]
async fn restart_restores_exact_turn_and_cancel_prevents_replay() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let id = Uuid::new_v4();
    let probe = MigrationProbe {
        environment_id: Uuid::new_v4(),
        thread_id: "thread".into(),
        last_run_id: Uuid::new_v4(),
        model: ModelSelection {
            instance_id: "codex".into(),
            model: "source".into(),
        },
        driver: ProviderDriver::Codex,
    };
    let target = MigrationTarget {
        environment_id: Uuid::new_v4(),
        project_id: "project".into(),
        project_root: "/home/dev/项目".into(),
        model: ModelSelection {
            instance_id: "codex".into(),
            model: "replacement".into(),
        },
        driver: ProviderDriver::Codex,
    };
    let queue = Migrations::load(home.path());
    let saved = drive(queue.save(id, &probe, &target)).await?;
    assert!(matches!(saved, Event::Stored(request, Ok(_)) if request == id));
    let directory = home.path().join("pending-migrations");
    fs::write(directory.join("incomplete.tmp"), b"{")?;
    fs::write(
        directory.join(format!("{}.json", Uuid::new_v4())),
        b"invalid",
    )?;
    let mut restored = Migrations::load(home.path());
    assert_eq!(restored.pending.len(), 1);
    let job = &restored.pending[&id];
    assert_eq!(job.intent.probe, probe);
    assert_eq!(job.intent.target, target);
    assert!(job.stage == Stage::Reconnecting);
    assert!(restored.contains(&probe));
    let mut another = probe.clone();
    another.environment_id = Uuid::new_v4();
    assert!(!restored.contains(&another));
    let done = drive(restored.remove(id, Stage::Cancelling)).await?;
    assert!(matches!(done, Event::Removed(request, true) if request == id));
    assert!(Migrations::load(home.path()).pending.is_empty());
    Ok(())
}

#[test]
fn a_late_model_preview_cannot_authorize_another_project() {
    use super::super::{Dialog, Project};
    let environment_id = Uuid::new_v4();
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "source".into(),
    };
    let probe = MigrationProbe {
        environment_id,
        thread_id: "thread".into(),
        last_run_id: Uuid::new_v4(),
        model: model.clone(),
        driver: ProviderDriver::Codex,
    };
    let target = MigrationTarget {
        environment_id: Uuid::new_v4(),
        project_id: "old".into(),
        project_root: "/project".into(),
        model,
        driver: ProviderDriver::Codex,
    };
    let destinations = ["old", "new"]
        .into_iter()
        .map(|id| Project {
            environment: target.environment_id,
            id: id.into(),
            label: id.into(),
            root: id.into(),
        })
        .collect();
    let mut dialog = Dialog::new(
        String::new(),
        Operation::Migrate {
            probe,
            waiting: false,
            destinations,
        },
    );
    let _ = dialog.update(SessionEvent::Select(0));
    let old = dialog.request;
    let _ = dialog.update(SessionEvent::Select(1));
    let _ = dialog.update(SessionEvent::Preview(
        old,
        Ok(Box::new(MigrationPreview {
            target,
            existing: None,
        })),
    ));
    assert_eq!(dialog.destination().map(|p| p.id.as_str()), Some("new"));
    assert!(dialog.preview.is_none());
    assert!(!dialog.can_submit());
}
