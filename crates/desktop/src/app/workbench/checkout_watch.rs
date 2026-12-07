use super::Message;
use iced::futures::{SinkExt, Stream};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher, event::ModifyKind};
use std::{path::Path, time::Duration};
use tokio::sync::mpsc;

fn git_path_changed(dir: &Path, path: &Path, kind: EventKind) -> bool {
    let Ok(relative) = path.strip_prefix(dir) else {
        return true;
    };
    if path.extension().is_some_and(|ext| ext == "lock")
        || relative.starts_with("objects")
        || relative.starts_with("logs")
    {
        return false;
    }
    // Windows can report a directory metadata change just from inspecting refs.
    // Recursive ref watches deliver separate events for changes to the files themselves.
    !matches!(
        kind,
        EventKind::Modify(ModifyKind::Any | ModifyKind::Metadata(_))
    ) || !path.is_dir()
}

fn watch(root: &Path, signal: mpsc::Sender<()>) -> notify::Result<RecommendedWatcher> {
    let directories = ice_code_server::local::files::WorkspaceFiles(root.to_owned())
        .git_directories()
        .ok();
    let metadata = directories
        .as_ref()
        .map(|(_, git, common)| (git.clone(), common.clone()));
    let changed = move |event: &Event| {
        if event.need_rescan() || event.paths.is_empty() {
            return true;
        }
        !matches!(event.kind, EventKind::Access(_))
            && event.paths.iter().any(|path| {
                let Some((git, common)) = &metadata else {
                    return true;
                };
                let dir = if path.starts_with(git) { git } else { common };
                git_path_changed(dir, path, event.kind)
            })
    };
    let mut signal = Some(signal);
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        match event {
            Ok(event) if changed(&event) => {
                if let Some(sender) = &signal {
                    let _ = sender.try_send(());
                }
            }
            Err(_) => {
                // Closing the channel tells the subscription to re-establish the watch.
                signal.take();
            }
            _ => {}
        }
    })?;
    if let Some((worktree, git, common)) = directories {
        watcher.watch(&worktree, RecursiveMode::Recursive)?;
        if !git.starts_with(&worktree) {
            watcher.watch(&git, RecursiveMode::NonRecursive)?;
        }
        if !common.starts_with(&worktree) {
            if common != git {
                watcher.watch(&common, RecursiveMode::NonRecursive)?;
            }
            let refs = common.join("refs");
            if refs.is_dir() {
                watcher.watch(&refs, RecursiveMode::Recursive)?;
            }
        }
    } else {
        watcher.watch(root, RecursiveMode::Recursive)?;
    }
    Ok(watcher)
}

pub(super) fn changes(path: &Path) -> impl Stream<Item = Message> + use<> {
    let path = path.to_owned();
    iced::stream::channel(1, async move |mut output| {
        let mut initial = true;
        loop {
            let (signal, mut events) = mpsc::channel(1);
            let root = path.clone();
            let watcher = tokio::task::spawn_blocking(move || watch(&root, signal)).await;
            // First registration does not trigger a duplicate read because switching
            // paths already reads; re-registration after an error rescans missed changes.
            let event = if initial {
                initial = false;
                Message::CheckoutWatchReady
            } else {
                Message::CheckoutChanged(path.clone())
            };
            if output.send(event).await.is_err() {
                return;
            }
            if let Ok(Ok(_watcher)) = watcher {
                while events.recv().await.is_some() {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    while events.try_recv().is_ok() {}
                    if output
                        .send(Message::CheckoutChanged(path.clone()))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            }
            // Only retry unavailable watches. A healthy, idle checkout never wakes this loop.
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    })
}
