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
    let directories = ice_workspace::files::WorkspaceFiles(root.to_owned())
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

struct CheckoutWatch {
    watcher: Option<RecommendedWatcher>,
    events: mpsc::Receiver<()>,
}

/// Emits once after registration and then only on changes or watch recovery.
pub fn checkout_changes(path: &Path) -> impl futures_util::Stream<Item = ()> + use<> {
    let path = path.to_owned();
    futures_util::stream::unfold(None::<CheckoutWatch>, move |active| {
        let root = path.clone();
        async move {
            if let Some(mut watch) = active {
                if watch.watcher.is_some() && watch.events.recv().await.is_some() {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    while watch.events.try_recv().is_ok() {}
                    return Some(((), Some(watch)));
                }
                // Only retry unavailable watches. A healthy, idle checkout never wakes this loop.
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
            let (signal, events) = mpsc::channel(1);
            let watcher = tokio::task::spawn_blocking(move || watch(&root, signal))
                .await
                .ok()
                .and_then(Result::ok);
            Some(((), Some(CheckoutWatch { watcher, events })))
        }
    })
}
