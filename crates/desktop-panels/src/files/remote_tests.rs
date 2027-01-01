use std::{fs, path::Path};

use super::{Load, Message, Panel, Source};
use ice::orchestration::{ModelSelection, Workspace};
use ice_code_server::{local::Session, sharing::Sharing};
use ice_desktop_client::remote::Remote;
use ice_workspace::files::TextEdit;
use iced::{
    Task,
    futures::StreamExt,
    widget::text_editor::{Action, Edit},
};
use serde_json::json;

async fn drive(panel: &mut Panel, source: Source<'_>, task: Task<Message>) {
    let mut tasks = vec![task];
    while let Some(task) = tasks.pop() {
        if let Some(mut stream) = iced_runtime::task::into_stream(task) {
            while let Some(action) = stream.next().await {
                if let iced_runtime::Action::Output(message) = action {
                    tasks.push(panel.update(message, source, "p"));
                }
            }
        }
    }
}

#[tokio::test]
async fn remote_saves_small_deltas_and_large_replacements_without_losing_conflicts()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let root = ice::workspace::open_directory(Path::new("project"), temp.path(), true)?;
    let file = root.join("example.txt");
    let base = format!(
        "\u{feff}{}末尾",
        format!("{}\r\n", "x".repeat(1022)).repeat(300)
    );
    fs::write(&file, &base)?;
    let mut workspace = Workspace::default();
    workspace.add_project("p".into(), root, "Project".into(), None)?;
    workspace.open_thread(
        "t".into(),
        "p".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "freehand".into(),
            model: "default".into(),
        },
    )?;
    fs::write(
        temp.path().join("workspace.json"),
        serde_json::to_vec(&workspace)?,
    )?;
    let session = Session::open_with_config(
        temp.path(),
        ice::config::ConfigFile::new(temp.path().join("config.toml")),
    )?;
    let sharing = Sharing::start(&session, temp.path())?;
    let mut permissions = vec!["orchestration:read".into(), "filesystem:read".into()];
    let address = sharing.local_address();
    let reader = Remote::pair(sharing.create("Reader", &permissions)?.url(address)).await?;
    permissions.push("filesystem:write".into());
    let remote = Remote::pair(sharing.create("Editor", &permissions)?.url(address)).await?;
    let path = json!({"projectId":"p","threadId":"t","path":"example.txt"});
    let preview = remote
        .request("workspace.previewFile", path.clone())
        .await?;
    assert_eq!(preview["supportsEdits"], true);
    let mut save = path.clone();
    save["expectedRevision"] = preview["revision"].clone();
    let edited = base.replace("末尾", "结尾");
    save["edit"] = json!(TextEdit::between(&base, &edited));
    assert!(serde_json::to_vec(&save)?.len() < 4096);
    let result = remote.request("workspace.saveFile", save.clone()).await?;
    assert_eq!(fs::read_to_string(&file)?, edited);
    assert!(
        remote
            .request("workspace.saveFile", save.clone())
            .await
            .is_err()
    );
    let big = "\"\\\t\n".repeat(128 * 1024);
    save["edit"] = json!(TextEdit::between(&edited, &big));
    save["expectedRevision"] = result["revision"].clone();
    assert!(
        reader
            .request("workspace.saveFile", save.clone())
            .await
            .is_err()
    );
    assert_eq!(fs::read_to_string(&file)?, edited);
    remote.request("workspace.saveFile", save.clone()).await?;
    assert_eq!(fs::read_to_string(&file)?, big);
    assert!(remote.request("workspace.saveFile", save).await.is_err());
    assert_eq!(fs::read_to_string(&file)?, big);

    fs::write(&file, &base)?;
    let mut panel = Panel::default();
    let source = Source::Remote {
        client: &remote,
        environment: uuid::Uuid::new_v4(),
        thread: Some("t"),
    };
    panel.set_scope(source, "p");
    let target = Path::new("example.txt");
    let first = panel.select(source, "p", target.into(), None);
    drive(&mut panel, source, first).await;
    let selection = panel.selection.as_ref().ok_or("no selection")?;
    let Load::Done(Ok(page)) = &selection.preview else {
        return Err("expected page".into());
    };
    assert!(
        page.window
            .as_ref()
            .is_some_and(|w| w.first == 1 && w.more_after)
    );
    assert!(
        page.file
            .text
            .as_ref()
            .is_some_and(|text| text.len() <= 65536)
    );
    assert!(!page.writable());

    let first_request = selection.request;
    let last = page.window.as_ref().ok_or("first window")?.last;
    let _ = panel.open_file_at(source, "p", target.into(), Some((last - 1, 1)));
    let down = || {
        Message::EditorAction(
            first_request,
            Action::Move(iced::widget::text_editor::Motion::Down),
        )
    };
    let next = panel.update(down(), source, "p");
    drive(&mut panel, source, next).await;
    let selection = panel.selection.as_ref().ok_or("missing adjacent page")?;
    assert!(selection.offset() > 0);
    let pos = selection
        .editor
        .as_ref()
        .ok_or("no editor")?
        .cursor()
        .position;
    assert_eq!(selection.offset() + pos.line + 1, last);

    let previous = panel.update(
        Message::EditorAction(
            first_request,
            Action::Move(iced::widget::text_editor::Motion::Up),
        ),
        source,
        "p",
    );
    let open = panel.open_file_at(source, "p", target.into(), Some((290, 2)));
    drive(&mut panel, source, open).await;
    drive(&mut panel, source, previous).await;
    let selection = panel.selection.as_ref().ok_or("missing target")?;
    let request = selection.request;
    let cursor = selection.editor.as_ref().ok_or("no editor")?.cursor();
    assert_eq!(cursor.position.line + selection.offset() + 1, 290);
    let key = |c| Message::EditorAction(request, Action::Edit(Edit::Insert(c)));
    let complete = panel.update(key('中'), source, "p");
    let _ = panel.update(key('文'), source, "p");
    let _ = panel.update(Message::Save(request), source, "p");
    drive(&mut panel, source, complete).await;
    let mut expected = base;
    expected.insert_str(3 + 289 * 1024 + 1, "中文");
    assert_eq!(fs::read(&file)?, expected.as_bytes());
    assert!(!panel.modified(target));

    let reload = panel.select(source, "p", target.into(), None);
    drive(&mut panel, source, reload).await;
    let request = panel.selection.as_ref().ok_or("missing reload")?.request;
    fs::write(&file, "replaced externally")?;
    let complete = panel.update(
        Message::EditorAction(request, Action::Edit(Edit::Insert('草'))),
        source,
        "p",
    );
    drive(&mut panel, source, complete).await;
    let save = panel.update(Message::Save(request), source, "p");
    drive(&mut panel, source, save).await;
    let selection = panel.selection.as_ref().ok_or("missing local draft")?;
    assert!(selection.editing.detached && selection.modified());
    assert!(
        selection
            .editor
            .as_ref()
            .is_some_and(|e| e.text().starts_with('草'))
    );
    assert_eq!(fs::read_to_string(&file)?, "replaced externally");
    Ok(())
}
