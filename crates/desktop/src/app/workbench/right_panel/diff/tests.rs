use super::super::{Layout, Message as PanelMessage, Panel as RightPanel, Surface, SurfaceMessage};
use super::*;
use crate::app::{backend::Backend, settings::Settings};
use ice::{
    config::ConfigFile,
    orchestration::{ModelSelection, Workspace},
};
use ice_code_server::local::files::WorkspaceFiles;
use iced::futures::StreamExt;
use std::{collections::VecDeque, fs, process::Command, time::Duration};

async fn drive(
    panel: &mut RightPanel,
    task: Task<PanelMessage>,
    backend: &Backend,
    settings: &Settings,
) {
    let mut tasks = VecDeque::from([task]);
    while let Some(task) = tasks.pop_front() {
        if let Some(mut actions) = iced_runtime::task::into_stream(task) {
            while let Some(action) = actions.next().await {
                if let iced_runtime::Action::Output(message) = action {
                    tasks.push_back(panel.update(message, backend, settings).task);
                }
            }
        }
    }
}

#[tokio::test]
async fn thread_switch_and_checkout_edits_keep_panels_and_selected_patch_in_sync()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("repo");
    let other = temp.path().join("linked");
    fs::create_dir(&root)?;
    let git = |args: &[&str]| -> io::Result<()> {
        let result = Command::new("git")
            .current_dir(&root)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgSign=false",
            ])
            .args(args)
            .output()?;
        if !result.status.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&result.stderr).into_owned(),
            ));
        }
        Ok(())
    };
    git(&["init", "-b", "main"])?;
    fs::write(root.join(".gitattributes"), "sample text eol=crlf\n")?;
    fs::write(root.join("sample"), "original\n")?;
    git(&["add", ".gitattributes", "sample"])?;
    git(&["commit", "-m", "initial"])?;
    git(&[
        "worktree",
        "add",
        "-b",
        "topic",
        other.to_str().ok_or("checkout path")?,
    ])?;
    fs::write(other.join("sample"), "first draft\n")?;
    let config = ConfigFile::new(temp.path().join("settings.toml"));
    let disabled = ["codex", "claude", "opencode", "pi"]
        .map(|provider| {
            format!("[providers.{provider}]\ndriver = \"{provider}\"\nenabled = false\n")
        })
        .concat();
    fs::write(config.path(), disabled)?;
    let session = Session::open_with_config(&temp.path().join("state"), config)?;
    let project = session.open_project(&root, temp.path())?;
    let mut ws = Workspace::default();
    ws.projects.insert(project.id.clone(), project.clone());
    for id in ["a", "b"] {
        ws.open_thread(
            id.into(),
            project.id.clone(),
            id.into(),
            ModelSelection {
                instance_id: "codex".into(),
                model: "test".into(),
            },
        )?;
    }
    ws.thread_mut("a")?.metadata.worktree_path = Some(other.clone());
    let settings = Settings::load_for_test(temp.path());
    let mut backend = Backend::default();
    backend.session = Some(session.clone());
    backend.workspace = ws.clone();
    let mut panel = RightPanel::default();
    let select = |panel: &mut RightPanel, id| {
        panel.sync(
            Some((&project.id, id)),
            backend.session.as_ref(),
            &backend.workspace,
        )
    };
    let task = select(&mut panel, "a");
    drive(&mut panel, task, &backend, &settings).await;
    let task = panel
        .update(PanelMessage::Open(Surface::Diff), &backend, &settings)
        .task;
    drive(&mut panel, task, &backend, &settings).await;
    let a = panel.scope.clone().ok_or("missing scope")?;
    let task = panel
        .update(
            PanelMessage::surface(a.clone(), SurfaceMessage::Diff(Message::Select(0))),
            &backend,
            &settings,
        )
        .task;
    drive(&mut panel, task, &backend, &settings).await;
    let _ = panel.update(PanelMessage::Expand, &backend, &settings);

    let late = panel.refresh_diff(backend.session.as_ref());
    let task = select(&mut panel, "b");
    drive(&mut panel, task, &backend, &settings).await;
    drive(&mut panel, late, &backend, &settings).await;
    assert_eq!(panel.layout(), Layout::Closed);
    assert_eq!(panel.active(), None);
    assert!(!panel.diff_visible());
    fs::write(other.join("sample"), "edited while B was open\n")?;
    let task = select(&mut panel, "a");
    drive(&mut panel, task, &backend, &settings).await;
    assert_eq!(panel.layout(), Layout::Expanded);
    assert_eq!(panel.active(), Some(&Surface::Diff));
    let selected_patch = |panel: &RightPanel| match &panel.surfaces[&a].diff.patch {
        Load::Ready(patch) => Some(patch.contents.clone()),
        _ => None,
    };
    assert!(
        selected_patch(&panel)
            .ok_or("missing patch")?
            .contains("edited while B was open")
    );

    let events = super::super::super::checkout_watch::changes(&other);
    iced::futures::pin_mut!(events);
    events.next().await.ok_or("watcher stopped")?;
    // Reading Changes in an idle linked worktree must not start another read on the old 8s cadence.
    WorkspaceFiles(other.clone()).repository()?;
    assert!(
        tokio::time::timeout(Duration::from_secs(9), events.next())
            .await
            .is_err(),
        "idle checkout requested another Git refresh"
    );
    git(&["branch", "from-main", "main"])?;
    tokio::time::timeout(Duration::from_secs(5), events.next())
        .await?
        .ok_or("missed shared ref change")?;
    fs::write(other.join("sample"), "external edit\n")?;
    fs::write(other.join("another"), "new file\n")?;
    tokio::time::timeout(Duration::from_secs(5), events.next())
        .await?
        .ok_or("watcher stopped")?;
    let task = panel.refresh_diff(backend.session.as_ref());
    drive(&mut panel, task, &backend, &settings).await;
    assert!(
        selected_patch(&panel)
            .ok_or("missing refreshed patch")?
            .contains("external edit")
    );
    assert_eq!(
        panel.surfaces[&a].diff.selected_path.as_deref(),
        Some(b"sample".as_slice())
    );
    let Load::Ready(list) = &panel.surfaces[&a].diff.files else {
        return Err("missing file list".into());
    };
    assert_eq!(list.files().len(), 2);
    let repo = WorkspaceFiles(other.clone())
        .repository()?
        .ok_or("missing repository")?;
    assert_eq!(repo.branch.as_deref(), Some("topic"));
    assert_eq!(repo.comparison.files.len(), 2);
    assert!(
        session
            .repository(&project.id)?
            .ok_or("missing main")?
            .comparison
            .files
            .is_empty()
    );

    fs::write(other.join("sample"), "original\n")?;
    let task = panel.refresh_diff(backend.session.as_ref());
    drive(&mut panel, task, &backend, &settings).await;
    assert!(panel.surfaces[&a].diff.selected.is_none());
    let mut restored = RightPanel::default();
    restored.restore(panel.saved(&ws));
    let _ = select(&mut restored, "b");
    assert_eq!(restored.layout(), Layout::Closed);
    let _ = select(&mut restored, "a");
    assert_eq!(restored.layout(), Layout::Expanded);
    Ok(())
}
